use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use enclave::{
    AttestationPolicy, BoxFuture, DisclosureChoice, Disclosures, FinishPreview, PartnerToken,
    SessionSpec, UnixSeconds, VerifiedLevel,
};
use hyper::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::cli::engine::DEFAULT_TABLE;
use crate::config::{AppEnv, Config, EnclaveConfig};
use crate::enclave::{EnclaveClient, HttpEnclave, parse_rejection, send_request};
use crate::payments;
use crate::payments::confirm::{ConfirmInput, confirm_payment};
use crate::payments::refund::{RefundPolicy, sweep_due};
use crate::rooms::state::BaseLevel;
use crate::rooms::{
    CheckContext, Compute, ComputeError, DispatchCompute, EngineCompute, Outcome, ParticipantToken,
    Partner, PartnerInput, RoomId, RoomKey, RoomStore, Submission, VerificationLevel,
};

const BENCH_SELF_TYPED_P95_LIMIT: Duration = Duration::from_millis(30);
const BENCH_VERIFIED_P95_LIMIT: Duration = Duration::from_millis(60);
const DEFAULT_ENCLAVE_URL: &str = "http://127.0.0.1:4000";
const ROOM_TTL_SECS: i64 = 7 * 86_400;

#[derive(Args)]
pub struct RoomArgs {
    #[command(subcommand)]
    command: RoomCommand,
}

#[derive(Args)]
struct LevelArgs {
    /// The base verification level the room asks of both partners.
    #[arg(long, default_value = "SELF_TYPED")]
    level: BaseLevel,
    /// A verification module on top of the base level.
    #[arg(long = "module")]
    modules: Vec<String>,
}

impl LevelArgs {
    fn level(&self, config: &Config) -> Result<VerificationLevel, String> {
        let checks: Vec<String> = match self.level {
            BaseLevel::SelfTyped => Vec::new(),
            BaseLevel::Verified => {
                VerificationLevel::verified(config.verified_checks.iter().copied())
                    .check_names()
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
        };
        VerificationLevel::from_parts(self.level.as_str(), &checks, &self.modules)
    }
}

#[derive(Subcommand)]
enum RoomCommand {
    /// Create a room and print its id, key, both participant tokens, and (for SELF_TYPED) invite path.
    Create {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Submit one partner's self-typed input. FILE is a partner input or couple fixture with "a" and "b".
    Submit {
        room_id: Uuid,
        #[arg(long)]
        partner: Partner,
        #[arg(long)]
        token: String,
        #[arg(long)]
        key: String,
        #[command(flatten)]
        level: LevelArgs,
        file: PathBuf,
    },
    /// Submit one partner's signed PartnerToken (a raw token string or path to a token / --tokens-only JSON file).
    SubmitToken {
        room_id: Uuid,
        #[arg(long)]
        partner: Partner,
        #[arg(long)]
        token: String,
        #[arg(long)]
        key: String,
        partner_token: String,
    },
    /// Record a flagged partner's disclosure on a HELD room.
    Disclose {
        room_id: Uuid,
        #[arg(long)]
        partner: Partner,
        #[arg(long)]
        token: String,
        #[arg(long)]
        key: String,
    },
    /// Re-verify a flagged partner on a HELD room with a fresh PartnerToken.
    Reverify {
        room_id: Uuid,
        #[arg(long)]
        partner: Partner,
        #[arg(long)]
        token: String,
        #[arg(long)]
        key: String,
        partner_token: String,
    },
    /// Expire every room still unopened or held 7 days after creation.
    Expire,
    /// Print a room's status, level, sealed partners, and events. No values.
    Show { room_id: Uuid },
    /// Add rooms with events for the funnel, on a test database only.
    Seed(crate::cli::seed::SeedArgs),
}

struct NoTable;

impl Compute for NoTable {
    fn check(&self, _: &Submission, _: &CheckContext) -> Result<VerificationLevel, ComputeError> {
        Err(ComputeError::Other(
            "this command does not load the percentile table",
        ))
    }

    fn compute<'a>(
        &'a self,
        _: &'a Submission,
        _: &'a Submission,
        _: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>> {
        Box::pin(async {
            Err(ComputeError::Other(
                "this command does not load the percentile table",
            ))
        })
    }
}

async fn connect_enclave(config: &Config) -> Result<HttpEnclave, Box<dyn std::error::Error>> {
    let enclave_cfg = match &config.enclave {
        Some(cfg) => cfg.clone(),
        None => {
            let policy = match config.env {
                AppEnv::Development => AttestationPolicy::Local,
                AppEnv::Production => AttestationPolicy::Nitro(None),
            };
            EnclaveConfig {
                url: DEFAULT_ENCLAVE_URL.to_owned(),
                attestation: policy,
            }
        }
    };
    Ok(HttpEnclave::connect(&enclave_cfg, config.env).await?)
}

async fn open_store(
    config: &Config,
    needs_engine: bool,
    needs_enclave: bool,
) -> Result<(RoomStore, Option<Arc<HttpEnclave>>), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let engine: Arc<dyn Compute> = if needs_engine {
        let table = std::env::var_os("TABLE_PATH")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_TABLE), PathBuf::from);
        Arc::new(EngineCompute::from_file(&table)?)
    } else {
        Arc::new(NoTable)
    };
    let enclave = if needs_enclave {
        Some(Arc::new(connect_enclave(config).await?))
    } else {
        None
    };
    let compute: Arc<dyn Compute> = match &enclave {
        Some(client) => Arc::new(DispatchCompute::new(
            engine,
            Some(client.clone() as Arc<dyn EnclaveClient>),
        )),
        None => engine,
    };
    let pool = PgPoolOptions::new().connect(&config.database_url).await?;
    Ok((RoomStore::new(pool, compute), enclave))
}

pub async fn run(config: &Config, args: RoomArgs) -> Result<(), Box<dyn std::error::Error>> {
    let needs_engine = matches!(args.command, RoomCommand::Submit { .. });
    let needs_enclave = matches!(
        args.command,
        RoomCommand::SubmitToken { .. }
            | RoomCommand::Disclose { .. }
            | RoomCommand::Reverify { .. }
    );
    let (store, _) = open_store(config, needs_engine, needs_enclave).await?;
    match args.command {
        RoomCommand::Create { level } => {
            let level = level.level(config)?;
            let invite = store.create(&level).await?;
            println!("room_id {}", invite.room_id.0);
            println!("key {}", invite.key.to_hex());
            println!("token_a {}", invite.token_a.to_hex());
            println!("token_b {}", invite.token_b.to_hex());
            match level.base {
                BaseLevel::SelfTyped => {
                    println!(
                        "invite /r/{}#{}",
                        invite.token_b.to_hex(),
                        invite.key.to_hex()
                    );
                }
                BaseLevel::Verified => {
                    let prefix = config.public_origin.as_deref().unwrap_or("");
                    println!(
                        "checkout {prefix}/r/{}/checkout#{}.{}",
                        invite.token_a.to_hex(),
                        invite.key.to_hex(),
                        invite.token_b.to_hex()
                    );
                }
            }
        }
        RoomCommand::Submit {
            room_id,
            partner,
            token,
            key,
            level,
            file,
        } => {
            let token = ParticipantToken::parse(&token)
                .ok_or("--token must be 64 lowercase hex characters")?;
            let key = RoomKey::parse(&key).ok_or("--key must be 64 lowercase hex characters")?;
            let input = read_input(&file, partner)?;
            let submission = Submission::self_typed(level.level(config)?, input);
            let outcome = store
                .submit(RoomId(room_id), partner, &token, &key, &submission)
                .await?;
            println!("{} -> {}", outcome.from, outcome.to);
        }
        RoomCommand::SubmitToken {
            room_id,
            partner,
            token,
            key,
            partner_token,
        } => {
            let token = ParticipantToken::parse(&token)
                .ok_or("--token must be 64 lowercase hex characters")?;
            let key = RoomKey::parse(&key).ok_or("--key must be 64 lowercase hex characters")?;
            let partner_token = read_partner_token(&partner_token, partner)?;
            let outcome = store
                .submit(
                    RoomId(room_id),
                    partner,
                    &token,
                    &key,
                    &Submission::verified(partner_token),
                )
                .await?;
            println!("{} -> {}", outcome.from, outcome.to);
        }
        RoomCommand::Disclose {
            room_id,
            partner,
            token,
            key,
        } => {
            let token = ParticipantToken::parse(&token)
                .ok_or("--token must be 64 lowercase hex characters")?;
            let key = RoomKey::parse(&key).ok_or("--key must be 64 lowercase hex characters")?;
            let outcome = store
                .disclose(RoomId(room_id), partner, &token, &key)
                .await?;
            println!("{} -> {}", outcome.from, outcome.to);
        }
        RoomCommand::Reverify {
            room_id,
            partner,
            token,
            key,
            partner_token,
        } => {
            let token = ParticipantToken::parse(&token)
                .ok_or("--token must be 64 lowercase hex characters")?;
            let key = RoomKey::parse(&key).ok_or("--key must be 64 lowercase hex characters")?;
            let partner_token = read_partner_token(&partner_token, partner)?;
            let outcome = store
                .reverify(RoomId(room_id), partner, &token, &key, &partner_token)
                .await?;
            println!("{} -> {}", outcome.from, outcome.to);
        }
        RoomCommand::Expire => {
            let now = OffsetDateTime::now_utc();
            let expired = store.expire_due(now).await?;
            let gateway = payments::build_gateway(&config.payment, store.pool());
            let policy = RefundPolicy::with_backoff(config.refund_backoff());
            let refunds = sweep_due(store.pool(), gateway.as_ref(), &policy, now).await?;
            println!("expired {expired}");
            if refunds.refunded > 0 || refunds.failed > 0 {
                println!("refunded {} failed {}", refunds.refunded, refunds.failed);
            }
        }
        RoomCommand::Show { room_id } => {
            let view = store
                .show(RoomId(room_id))
                .await?
                .ok_or_else(|| format!("no room {room_id}"))?;
            println!("status {}", view.status);
            println!("level {}", view.level);
            if let Some(paid_at) = view.paid_at {
                println!("paid_at {paid_at}");
            }
            let sealed = if view.sealed_by.is_empty() {
                "none".to_owned()
            } else {
                view.sealed_by
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            println!("sealed_input {sealed}");
            println!("results_stored {}", view.results_stored);
            for e in view.events {
                println!(
                    "event {} {} -> {} at {}",
                    e.event,
                    e.from.map_or("-", |s| s.as_str()),
                    e.to,
                    e.at
                );
            }
        }
        RoomCommand::Seed(args) => crate::cli::seed::seed(store.pool(), config, &args).await?,
    }
    Ok(())
}

fn read_input(path: &Path, partner: Partner) -> Result<PartnerInput, Box<dyn std::error::Error>> {
    let mut value: Value = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| format!("{} is not JSON", path.display()))?;
    if let Some(obj) = value.as_object_mut()
        && obj.contains_key("a")
        && obj.contains_key("b")
    {
        value = obj.remove(partner.as_str()).unwrap_or(Value::Null);
    }
    Ok(PartnerInput::from_json(value)?)
}

fn read_partner_token(
    arg: &str,
    partner: Partner,
) -> Result<PartnerToken, Box<dyn std::error::Error>> {
    let path = Path::new(arg);
    let raw = if path.is_file() {
        std::fs::read_to_string(path)?
    } else {
        arg.to_owned()
    };
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        let value: Value = serde_json::from_str(trimmed)?;
        let field = match partner {
            Partner::A => "token_a",
            Partner::B => "token_b",
        };
        let token = value
            .get(field)
            .and_then(Value::as_str)
            .ok_or_else(|| format!("JSON token file is missing {field}"))?;
        return Ok(PartnerToken::from_wire(token.to_owned()));
    }
    if trimmed.is_empty() {
        return Err("partner token is empty".into());
    }
    Ok(PartnerToken::from_wire(trimmed.to_owned()))
}

pub async fn bench(
    config: &Config,
    rooms: usize,
    base: BaseLevel,
) -> Result<(), Box<dyn std::error::Error>> {
    match base {
        BaseLevel::SelfTyped => bench_self_typed(config, rooms).await,
        BaseLevel::Verified => bench_verified(config, rooms).await,
    }
}

async fn bench_self_typed(config: &Config, rooms: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (store, _) = open_store(config, true, false).await?;
    let store = &store;
    let rooms = rooms.max(1);
    let level = VerificationLevel::self_typed();
    let input = |net: i64, sex: &str, birth_year: i64| {
        PartnerInput::from_json(json!({
            "net_assets": net,
            "take_home_monthly": 3_400_000,
            "spending_monthly": 1_600_000,
            "sex": sex,
            "birth_year": birth_year,
            "allowance_to_parents": "under_300k",
            "rent_by_transfer": "500k_to_1m",
            "other_transfers": "none",
        }))
    };
    let gateway = payments::build_gateway(&config.payment, store.pool());
    let mut ids = Vec::with_capacity(rooms);
    let mut timings = Vec::with_capacity(rooms);
    for i in 0..rooms {
        let invite = store.create(&level).await?;
        ids.push(invite.room_id.0);
        confirm_payment(
            store.pool(),
            gateway.as_ref(),
            config.verified_price_won,
            ConfirmInput {
                room_id: invite.room_id,
                payment_key: format!("bench-room-{}", invite.room_id.0),
                amount_won: config.verified_price_won,
            },
        )
        .await?;
        let sub_a = Submission::self_typed(
            level.clone(),
            input(150_000_000 + i as i64 * 100_000, "female", 1994)?,
        );
        store
            .submit(
                invite.room_id,
                Partner::A,
                &invite.token_a,
                &invite.key,
                &sub_a,
            )
            .await?;
        let sub_b = Submission::self_typed(
            level.clone(),
            input(90_000_000 - i as i64 * 100_000, "male", 1993)?,
        );
        let started = Instant::now();
        store
            .submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                &sub_b,
            )
            .await?;
        timings.push(started.elapsed());
    }
    sqlx::query("DELETE FROM rooms WHERE id = ANY($1)")
        .bind(&ids)
        .execute(store.pool())
        .await?;
    report_bench(rooms, timings, BENCH_SELF_TYPED_P95_LIMIT)
}

#[derive(Deserialize)]
struct AuthWire {
    handle: String,
}

#[derive(Deserialize)]
struct TokenWire {
    partner_token: PartnerToken,
}

async fn mint_bench_token(
    client: &HttpEnclave,
    room_id: RoomId,
    partner: Partner,
    level: VerifiedLevel,
    persona: &str,
    net_assets: i64,
) -> Result<PartnerToken, Box<dyn std::error::Error>> {
    let now = UnixSeconds::now();
    let opened = client
        .create_session(&SessionSpec {
            room_id: enclave::RoomId::from_bytes(*room_id.0.as_bytes()),
            partner: partner.to_enclave(),
            level,
            room_expires_at: UnixSeconds(now.0 + ROOM_TTL_SECS),
        })
        .await?;
    let sid = opened.session_id.to_hex();
    let http = client.http();
    let base = client.base_url();

    let auth_body = serde_json::to_vec(&json!({
        "identity": {
            "name": format!("테스트 {persona}"),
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

    let (status, body) = send_request(
        http,
        base,
        Method::POST,
        &format!("/v1/sessions/{sid}/finish"),
        Some(b"{}".to_vec()),
    )
    .await?;
    if status != StatusCode::OK {
        return Err(parse_rejection(status, &body).into());
    }
    let preview: FinishPreview = serde_json::from_slice(&body)?;
    if preview.requires_disclosure {
        let disc_body = serde_json::to_vec(&json!({ "choice": DisclosureChoice::Hold }))?;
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
    Ok(minted.partner_token)
}

async fn bench_verified(config: &Config, rooms: usize) -> Result<(), Box<dyn std::error::Error>> {
    let (store, enclave) = open_store(config, false, true).await?;
    let enclave = enclave.ok_or("enclave client missing")?;
    let rooms = rooms.max(1);
    let level = VerificationLevel::verified(config.verified_checks.iter().copied());
    let enclave_level = level
        .to_enclave()
        .ok_or("verified level could not convert to enclave level")?;

    let gateway = payments::build_gateway(&config.payment, store.pool());
    let mut ids = Vec::with_capacity(rooms);
    let mut timings = Vec::with_capacity(rooms);
    for i in 0..rooms {
        let invite = store.create(&level).await?;
        ids.push(invite.room_id.0);
        confirm_payment(
            store.pool(),
            gateway.as_ref(),
            config.verified_price_won,
            ConfirmInput {
                room_id: invite.room_id,
                payment_key: format!("bench-room-{}", invite.room_id.0),
                amount_won: config.verified_price_won,
            },
        )
        .await?;
        let token_a = mint_bench_token(
            &enclave,
            invite.room_id,
            Partner::A,
            enclave_level.clone(),
            "steady",
            150_000_000 + i as i64 * 100_000,
        )
        .await?;
        let token_b = mint_bench_token(
            &enclave,
            invite.room_id,
            Partner::B,
            enclave_level.clone(),
            "rising",
            190_000_000 - i as i64 * 100_000,
        )
        .await?;
        store
            .submit(
                invite.room_id,
                Partner::A,
                &invite.token_a,
                &invite.key,
                &Submission::verified(token_a),
            )
            .await?;
        let sub_b = Submission::verified(token_b);
        let started = Instant::now();
        store
            .submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                &sub_b,
            )
            .await?;
        timings.push(started.elapsed());
    }
    sqlx::query("DELETE FROM rooms WHERE id = ANY($1)")
        .bind(&ids)
        .execute(store.pool())
        .await?;
    report_bench(rooms, timings, BENCH_VERIFIED_P95_LIMIT)
}

fn report_bench(
    rooms: usize,
    mut timings: Vec<Duration>,
    limit: Duration,
) -> Result<(), Box<dyn std::error::Error>> {
    timings.sort();
    let at =
        |q: f64| timings[((timings.len() as f64 * q).ceil() as usize).clamp(1, timings.len()) - 1];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let p95 = at(0.95);
    println!(
        "second submit over {rooms} rooms: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        ms(at(0.50)),
        ms(p95),
        ms(at(1.0))
    );
    if p95 > limit {
        return Err(format!("p95 {:.2} ms exceeds {} ms", ms(p95), limit.as_millis()).into());
    }
    println!("pass: p95 within {} ms", limit.as_millis());
    Ok(())
}
