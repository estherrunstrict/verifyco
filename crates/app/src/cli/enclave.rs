use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use enclave::{
    AttestationPolicy, CheckKind, DisclosureChoice, Disclosures, FinishPreview, Partner,
    PartnerHeader, PartnerToken, PinnedKey, ReportToken, RoomId, SessionSpec, UnixSeconds,
    VerifiedLevel,
};
use hyper::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::config::{AppEnv, Config, EnclaveConfig};
use crate::enclave::{CombineInput, EnclaveClient, HttpEnclave, parse_rejection, send_request};

const FINISH_P95_LIMIT: Duration = Duration::from_millis(20);
const COMBINE_P95_LIMIT: Duration = Duration::from_millis(10);
const DEMO_P95_LIMIT: Duration = Duration::from_millis(100);
const ROOM_TTL_SECS: i64 = 7 * 86_400;

#[derive(Debug, Args)]
pub struct EnclaveArgs {
    #[command(subcommand)]
    pub command: EnclaveCommand,
}

#[derive(Debug, Subcommand)]
pub enum EnclaveCommand {
    /// Drive the enclave stand-in as two browsers would and verify the resulting report token.
    Demo {
        /// Two persona names (pass `--persona` twice, e.g. `--persona steady --persona rising`).
        #[arg(long = "persona", required_unless_present = "live", num_args = 1)]
        personas: Vec<String>,
        /// Run one live provider session (e.g. `--provider codef-sandbox`) without fake approval.
        #[arg(long)]
        live: bool,
        #[arg(long, env = "ENCLAVE_URL", default_value = "http://127.0.0.1:4000")]
        enclave_url: String,
        #[arg(long)]
        room_id: Option<Uuid>,
        /// Comma-separated Clean Pass checks (`national_tax,local_tax,health_insurance`).
        #[arg(long)]
        checks: Option<String>,
        #[arg(long)]
        disclose_a: bool,
        #[arg(long)]
        disclose_b: bool,
        /// Print only the room id and both partner tokens without calling combine.
        #[arg(long)]
        tokens_only: bool,
        /// Write the raw signed report token to this file.
        #[arg(long)]
        report_out: Option<PathBuf>,
    },
    /// Verify a saved report or partner token against the enclave's attested public key.
    VerifyToken {
        file: PathBuf,
        #[arg(long, env = "ENCLAVE_URL", default_value = "http://127.0.0.1:4000")]
        enclave_url: String,
        /// Optional base64url Ed25519 verifying key for offline verification.
        #[arg(long)]
        verifying_key: Option<String>,
    },
    /// Measure localhost p95 latency of finish, combine, and the full demo flow.
    Bench {
        #[arg(long, default_value_t = 1000)]
        sessions: usize,
        #[arg(long, env = "ENCLAVE_URL", default_value = "http://127.0.0.1:4000")]
        enclave_url: String,
        #[arg(long, default_value = "steady")]
        persona_a: String,
        #[arg(long, default_value = "rising")]
        persona_b: String,
    },
    /// Generate a dev key file for `verify-enclave serve --keys file:<path>`.
    Keygen {
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Deserialize)]
struct AuthWire {
    handle: String,
}

#[derive(Deserialize)]
struct TokenWire {
    partner_token: PartnerToken,
    header: PartnerHeader,
}

#[derive(Serialize)]
struct TokensOnlyOut {
    room_id: RoomId,
    token_a: PartnerToken,
    token_b: PartnerToken,
    header_a: PartnerHeader,
    header_b: PartnerHeader,
}

struct PartnerRun {
    token: PartnerToken,
    header: PartnerHeader,
    finish_elapsed: Duration,
    years_used: u8,
}

pub async fn run(args: EnclaveArgs) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        EnclaveCommand::Demo {
            personas,
            live,
            enclave_url,
            room_id,
            checks,
            disclose_a,
            disclose_b,
            tokens_only,
            report_out,
        } => {
            let level = parse_checks(checks.as_deref())?;
            let room_id =
                room_id.map_or_else(RoomId::generate, |u| RoomId::from_bytes(*u.as_bytes()));
            let client = connect_local(&enclave_url).await?;

            if live {
                let run =
                    run_live_partner(&client, room_id, Partner::A, level, 150_000_000, disclose_a)
                        .await?;
                run.token
                    .verify_header(client.verifying_key(), UnixSeconds::now())?;
                if let Some(path) = report_out {
                    std::fs::write(&path, run.token.as_str())?;
                }
                let out = json!({
                    "room_id": room_id,
                    "years_used": run.years_used,
                    "header": run.header,
                    "partner_token": run.token,
                });
                println!("{}", serde_json::to_string_pretty(&out)?);
                return Ok(());
            }

            if personas.len() != 2 {
                return Err(format!(
                    "expected exactly two --persona flags, got {}",
                    personas.len()
                )
                .into());
            }
            let run_a = run_browser_partner(
                &client,
                PartnerDemo {
                    room_id,
                    partner: Partner::A,
                    level: level.clone(),
                    persona: &personas[0],
                    net_assets: 150_000_000,
                    disclose: disclose_a,
                    fetch_approve_page: true,
                },
            )
            .await?;
            let run_b = run_browser_partner(
                &client,
                PartnerDemo {
                    room_id,
                    partner: Partner::B,
                    level,
                    persona: &personas[1],
                    net_assets: 190_000_000,
                    disclose: disclose_b,
                    fetch_approve_page: true,
                },
            )
            .await?;

            let now = UnixSeconds::now();
            run_a.token.verify_header(client.verifying_key(), now)?;
            run_b.token.verify_header(client.verifying_key(), now)?;

            if tokens_only {
                let out = TokensOnlyOut {
                    room_id,
                    token_a: run_a.token,
                    token_b: run_b.token,
                    header_a: run_a.header,
                    header_b: run_b.header,
                };
                println!("{}", serde_json::to_string_pretty(&out)?);
                return Ok(());
            }

            let combined = client
                .combine(&CombineInput {
                    token_a: run_a.token,
                    token_b: run_b.token,
                    disclosures: Disclosures::NONE,
                })
                .await?;
            let payload = combined
                .report_token
                .verify(client.verifying_key(), UnixSeconds::now())?;

            if let Some(path) = report_out {
                std::fs::write(&path, combined.report_token.as_str())?;
            }

            let summary = json!({
                "room_id": room_id,
                "header_a": run_a.header,
                "header_b": run_b.header,
                "held": combined.held,
                "flagged": combined.flagged,
                "report_token": combined.report_token.as_str(),
                "report": payload,
            });
            println!("{}", serde_json::to_string_pretty(&summary)?);
            Ok(())
        }
        EnclaveCommand::VerifyToken {
            file,
            enclave_url,
            verifying_key,
        } => {
            let raw = std::fs::read_to_string(&file)?;
            let token_str = raw.trim();
            let pinned = match verifying_key {
                Some(encoded) => {
                    PinnedKey::from_base64url(encoded.trim()).ok_or("invalid --verifying-key")?
                }
                None => connect_local(&enclave_url).await?.verifying_key().clone(),
            };
            let now = UnixSeconds::now();
            let report = ReportToken::from_wire(token_str.to_owned());
            match report.verify(&pinned, now) {
                Ok(payload) => {
                    println!("{}", serde_json::to_string_pretty(&payload)?);
                    return Ok(());
                }
                Err(enclave::TokenError::Malformed | enclave::TokenError::WrongKind) => {}
                Err(err) => return Err(err.into()),
            }
            let partner = PartnerToken::from_wire(token_str.to_owned());
            let header = partner.verify_header(&pinned, now)?;
            println!("{}", serde_json::to_string_pretty(&header)?);
            Ok(())
        }
        EnclaveCommand::Bench {
            sessions,
            enclave_url,
            persona_a,
            persona_b,
        } => run_bench(&enclave_url, sessions, &persona_a, &persona_b).await,
        EnclaveCommand::Keygen { out } => run_keygen(out.as_deref()),
    }
}

async fn connect_local(enclave_url: &str) -> Result<HttpEnclave, Box<dyn std::error::Error>> {
    let (env, attestation) = Config::parse_env_and_attestation(|name| std::env::var(name).ok())?;
    let policy = match (env, attestation) {
        (AppEnv::Development, None) => AttestationPolicy::Local,
        (AppEnv::Production, None) => AttestationPolicy::Nitro(None),
        (_, Some(policy)) => policy,
    };
    let cfg = EnclaveConfig {
        url: enclave_url.to_owned(),
        attestation: policy,
    };
    Ok(HttpEnclave::connect(&cfg, env).await?)
}

fn parse_checks(raw: Option<&str>) -> Result<VerifiedLevel, Box<dyn std::error::Error>> {
    let Some(raw) = raw else {
        return Ok(VerifiedLevel::all_checks());
    };
    let mut checks = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let kind = match part {
            "national_tax" => CheckKind::NationalTax,
            "local_tax" => CheckKind::LocalTax,
            "health_insurance" => CheckKind::HealthInsurance,
            other => return Err(format!("unknown check {other:?}").into()),
        };
        checks.push(kind);
    }
    Ok(VerifiedLevel::with_checks(checks))
}

struct PartnerDemo<'a> {
    room_id: RoomId,
    partner: Partner,
    level: VerifiedLevel,
    persona: &'a str,
    net_assets: i64,
    disclose: bool,
    fetch_approve_page: bool,
}

async fn run_browser_partner(
    client: &HttpEnclave,
    demo: PartnerDemo<'_>,
) -> Result<PartnerRun, Box<dyn std::error::Error>> {
    let now = UnixSeconds::now();
    let opened = client
        .create_session(&SessionSpec {
            room_id: demo.room_id,
            partner: demo.partner,
            level: demo.level,
            room_expires_at: UnixSeconds(now.0 + ROOM_TTL_SECS),
            room_anchor_at: None,
        })
        .await?;
    let sid = opened.session_id.to_hex();
    let http = client.http();
    let base = client.base_url();

    let auth_body = serde_json::to_vec(&json!({
        "identity": {
            "name": format!("테스트 {}", demo.persona),
            "birth_date": { "year": 1994, "month": 4, "day": 17 },
            "phone": "01012345678",
            "carrier": "kt"
        },
        "method": "kakao"
    }))?;
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/auth"),
        Some(auth_body),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let auth: AuthWire = serde_json::from_slice(&body)?;

    if demo.fetch_approve_page {
        let (status, html) = send_request(
            http,
            base,
            Method::GET,
            &format!("/dev/approve/{}", auth.handle),
            None,
        )
        .await?;
        if status != StatusCode::OK || !std::str::from_utf8(&html)?.contains("승인") {
            return Err("fake approval page missing 승인 button".into());
        }
    }

    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/dev/approve/{}", auth.handle),
        Some(b"decision=approve".to_vec()),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }

    let answers_body = serde_json::to_vec(&json!({
        "allowance_to_parents": "none",
        "rent_by_transfer": "500k_to_1m",
        "other_transfers": "none",
        "net_assets": demo.net_assets
    }))?;
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/answers"),
        Some(answers_body),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }

    let finish_started = Instant::now();
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/finish"),
        Some(b"{}".to_vec()),
    )
    .await?;
    let finish_elapsed = finish_started.elapsed();
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let preview: FinishPreview = serde_json::from_slice(&body)?;

    if preview.requires_disclosure {
        let choice = if demo.disclose {
            DisclosureChoice::Disclose
        } else {
            DisclosureChoice::Hold
        };
        let disc_body = serde_json::to_vec(&json!({ "choice": choice }))?;
        let (status, body) = send_request(
            http,
            base,
            Method::POST,
            &format!("/v1/sessions/{sid}/disclosure"),
            Some(disc_body),
        )
        .await?;
        if status != StatusCode::OK {
            return Err(parse_rejection(status, &body).into());
        }
    }

    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/token"),
        Some(b"{}".to_vec()),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let minted: TokenWire = serde_json::from_slice(&body)?;

    Ok(PartnerRun {
        token: minted.partner_token,
        header: minted.header,
        finish_elapsed,
        years_used: preview.years_used,
    })
}

async fn run_live_partner(
    client: &HttpEnclave,
    room_id: RoomId,
    partner: Partner,
    level: VerifiedLevel,
    net_assets: i64,
    disclose: bool,
) -> Result<PartnerRun, Box<dyn std::error::Error>> {
    let now = UnixSeconds::now();
    let opened = client
        .create_session(&SessionSpec {
            room_id,
            partner,
            level,
            room_expires_at: UnixSeconds(now.0 + ROOM_TTL_SECS),
            room_anchor_at: None,
        })
        .await?;
    let sid = opened.session_id.to_hex();
    let http = client.http();
    let base = client.base_url();

    let auth_body = serde_json::to_vec(&json!({
        "identity": {
            "name": "홍길동",
            "birth_date": { "year": 1990, "month": 1, "day": 1 },
            "phone": "01012345678",
            "carrier": "skt"
        },
        "method": "kakao"
    }))?;
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/auth"),
        Some(auth_body),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let _auth: AuthWire = serde_json::from_slice(&body)?;

    let answers_body = serde_json::to_vec(&json!({
        "allowance_to_parents": "none",
        "rent_by_transfer": "500k_to_1m",
        "other_transfers": "none",
        "net_assets": net_assets
    }))?;
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/answers"),
        Some(answers_body),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }

    let finish_started = Instant::now();
    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/finish"),
        Some(b"{}".to_vec()),
    )
    .await?;
    let finish_elapsed = finish_started.elapsed();
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let preview: FinishPreview = serde_json::from_slice(&body)?;

    if preview.requires_disclosure {
        let choice = if disclose {
            DisclosureChoice::Disclose
        } else {
            DisclosureChoice::Hold
        };
        let disc_body = serde_json::to_vec(&json!({ "choice": choice }))?;
        let (status, body) = send_request(
            http,
            base,
            Method::POST,
            &format!("/v1/sessions/{sid}/disclosure"),
            Some(disc_body),
        )
        .await?;
        if status != StatusCode::OK {
            return Err(parse_rejection(status, &body).into());
        }
    }

    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/token"),
        Some(b"{}".to_vec()),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let minted: TokenWire = serde_json::from_slice(&body)?;

    Ok(PartnerRun {
        token: minted.partner_token,
        header: minted.header,
        finish_elapsed,
        years_used: preview.years_used,
    })
}

async fn run_bench(
    enclave_url: &str,
    sessions: usize,
    persona_a: &str,
    persona_b: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let client = connect_local(enclave_url).await?;
    let level = VerifiedLevel::all_checks();
    let couples = (sessions.max(2)).div_ceil(2);

    for _ in 0..5 {
        let room_id = RoomId::generate();
        let a = run_browser_partner(
            &client,
            PartnerDemo {
                room_id,
                partner: Partner::A,
                level: level.clone(),
                persona: persona_a,
                net_assets: 150_000_000,
                disclose: false,
                fetch_approve_page: false,
            },
        )
        .await?;
        let b = run_browser_partner(
            &client,
            PartnerDemo {
                room_id,
                partner: Partner::B,
                level: level.clone(),
                persona: persona_b,
                net_assets: 190_000_000,
                disclose: false,
                fetch_approve_page: false,
            },
        )
        .await?;
        let _ = client
            .combine(&CombineInput {
                token_a: a.token,
                token_b: b.token,
                disclosures: Disclosures::NONE,
            })
            .await?;
    }

    let mut finish_times = Vec::with_capacity(couples * 2);
    let mut combine_times = Vec::with_capacity(couples);
    let mut demo_times = Vec::with_capacity(couples);

    for _ in 0..couples {
        let room_id = RoomId::generate();
        let demo_start = Instant::now();
        let a = run_browser_partner(
            &client,
            PartnerDemo {
                room_id,
                partner: Partner::A,
                level: level.clone(),
                persona: persona_a,
                net_assets: 150_000_000,
                disclose: false,
                fetch_approve_page: false,
            },
        )
        .await?;
        let b = run_browser_partner(
            &client,
            PartnerDemo {
                room_id,
                partner: Partner::B,
                level: level.clone(),
                persona: persona_b,
                net_assets: 190_000_000,
                disclose: false,
                fetch_approve_page: false,
            },
        )
        .await?;
        finish_times.push(a.finish_elapsed);
        finish_times.push(b.finish_elapsed);

        let combine_start = Instant::now();
        let combined = client
            .combine(&CombineInput {
                token_a: a.token,
                token_b: b.token,
                disclosures: Disclosures::NONE,
            })
            .await?;
        combine_times.push(combine_start.elapsed());
        combined
            .report_token
            .verify(client.verifying_key(), UnixSeconds::now())?;
        demo_times.push(demo_start.elapsed());
    }

    finish_times.sort_unstable();
    combine_times.sort_unstable();
    demo_times.sort_unstable();

    let p = |v: &[Duration], q: usize| v[(v.len() * q).div_ceil(100).saturating_sub(1)];
    let finish_p95 = p(&finish_times, 95);
    let combine_p95 = p(&combine_times, 95);
    let demo_p95 = p(&demo_times, 95);

    let pass = finish_p95 <= FINISH_P95_LIMIT
        && combine_p95 <= COMBINE_P95_LIMIT
        && demo_p95 <= DEMO_P95_LIMIT;
    let verdict = if pass { "pass" } else { "FAIL" };

    println!(
        "bench enclave: {} sessions ({couples} demos)\n\
         finish:  p50 {:?}, p95 {:?}, p99 {:?}, max {:?} (limit <= 20ms)\n\
         combine: p50 {:?}, p95 {:?}, p99 {:?}, max {:?} (limit <= 10ms)\n\
         demo:    p50 {:?}, p95 {:?}, p99 {:?}, max {:?} (limit <= 100ms)\n\
         verdict: {verdict}",
        finish_times.len(),
        p(&finish_times, 50),
        finish_p95,
        p(&finish_times, 99),
        finish_times[finish_times.len() - 1],
        p(&combine_times, 50),
        combine_p95,
        p(&combine_times, 99),
        combine_times[combine_times.len() - 1],
        p(&demo_times, 50),
        demo_p95,
        p(&demo_times, 99),
        demo_times[demo_times.len() - 1],
    );

    if pass {
        Ok(())
    } else {
        Err("enclave perf rule failed".into())
    }
}

fn run_keygen(out: Option<&std::path::Path>) -> Result<(), Box<dyn std::error::Error>> {
    let mut signing = [0u8; 32];
    let mut sealing = [0u8; 32];
    rand::fill(&mut signing);
    rand::fill(&mut sealing);
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
    };
    let text = serde_json::to_string_pretty(&json!({
        "signing_key": hex(&signing),
        "sealing_key": hex(&sealing),
    }))?;
    match out {
        Some(path) => {
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(path)?;
                f.write_all(text.as_bytes())?;
            }
            #[cfg(not(unix))]
            {
                std::fs::write(path, text.as_bytes())?;
            }
        }
        None => println!("{text}"),
    }
    Ok(())
}
