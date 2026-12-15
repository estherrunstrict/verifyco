use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;

use enclave::{
    Arrears, AttestationError, AttestationNonce, AttestationPolicy, Check, CoarseInput,
    DEFAULT_REPORT_TTL_SECS, DisclosureChoice, Disclosures, EnclaveKeys, FakeProvider, KeyRing,
    Partner, PartnerHeader, PartnerToken, ReportToken, RoomId, SessionSpec, SessionStore,
    TOKEN_VERSION, UnixSeconds, VerifiedInput, VerifiedLevel, YearFigures, Years, combine, refresh,
};
use engine::{
    AllowanceToParents, BirthYear, NetAssets, OtherTransfers, PercentileTable, RentByTransfer, Sex,
};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use verify::config::{AppEnv, Config, ConfigError, EnclaveConfig};
use verify::enclave::{CombineInput, EnclaveClient, EnclaveError, HttpEnclave};

fn synthetic_table() -> Arc<PercentileTable> {
    let text = include_str!("../../../fixtures/mdis/synthetic-table.json");
    Arc::new(serde_json::from_str(text).unwrap())
}

struct MockEnclave {
    addr: SocketAddr,
    keys: Arc<KeyRing>,
    _task: tokio::task::JoinHandle<()>,
}

async fn start_mock_enclave(tamper_combine_token: bool) -> MockEnclave {
    let keys = Arc::new(KeyRing::single(EnclaveKeys::ephemeral()));
    let table = synthetic_table();
    let sessions = Arc::new(SessionStore::new(
        Arc::new(FakeProvider::new()),
        table.clone(),
        SessionStore::DEFAULT_LIMITS,
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let keys_srv = keys.clone();
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = stream.set_nodelay(true);
            let keys = keys_srv.clone();
            let table = table.clone();
            let sessions = sessions.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<Incoming>| {
                    let keys = keys.clone();
                    let table = table.clone();
                    let sessions = sessions.clone();
                    async move {
                        let method = req.method().clone();
                        let path = req.uri().path().to_owned();
                        let query = req.uri().query().map(str::to_owned);
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let now = UnixSeconds::now();

                        let resp = if method == Method::GET && path == "/v1/attestation" {
                            let nonce = query
                                .as_deref()
                                .and_then(|q| q.strip_prefix("nonce="))
                                .and_then(AttestationNonce::parse_hex)
                                .unwrap();
                            let doc = keys.active().attest_local(&nonce, now);
                            json_resp(StatusCode::OK, &doc)
                        } else if method == Method::POST && path == "/v1/sessions" {
                            let spec: SessionSpec = serde_json::from_slice(&body).unwrap();
                            let (sid, exp) = sessions.create(spec).unwrap();
                            json_resp(
                                StatusCode::CREATED,
                                &json!({ "session_id": sid, "expires_at": exp }),
                            )
                        } else if method == Method::POST && path == "/v1/combine" {
                            let v: Value = serde_json::from_slice(&body).unwrap();
                            let ta =
                                PartnerToken::from_wire(v["token_a"].as_str().unwrap().to_owned());
                            let tb =
                                PartnerToken::from_wire(v["token_b"].as_str().unwrap().to_owned());
                            let disclosures: Disclosures =
                                serde_json::from_value(v["disclosures"].clone()).unwrap();
                            let mut out = combine(
                                &keys,
                                &table,
                                &ta,
                                &tb,
                                disclosures,
                                DEFAULT_REPORT_TTL_SECS,
                                now,
                            )
                            .unwrap();
                            if tamper_combine_token {
                                let mut raw = out.report_token.as_str().to_owned();
                                raw.push('A');
                                out.report_token = ReportToken::from_wire(raw);
                            }
                            json_resp(StatusCode::OK, &out)
                        } else if method == Method::POST && path == "/v1/refresh" {
                            let v: Value = serde_json::from_slice(&body).unwrap();
                            let tok = ReportToken::from_wire(
                                v["report_token"].as_str().unwrap().to_owned(),
                            );
                            let refreshed =
                                refresh(&keys, &tok, DEFAULT_REPORT_TTL_SECS, now).unwrap();
                            json_resp(StatusCode::OK, &json!({ "report_token": refreshed }))
                        } else {
                            json_resp(StatusCode::NOT_FOUND, &json!({ "error": "not_found" }))
                        };
                        Ok::<_, std::convert::Infallible>(resp)
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });

    MockEnclave {
        addr,
        keys,
        _task: task,
    }
}

fn json_resp<T: serde::Serialize>(status: StatusCode, val: &T) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(serde_json::to_vec(val).unwrap())))
        .unwrap()
}

fn sample_token(keys: &EnclaveKeys, room_id: RoomId, partner: Partner) -> PartnerToken {
    let input = VerifiedInput {
        years: Years::new(vec![
            YearFigures::new(2023, 44_000_000, 18_000_000).unwrap(),
            YearFigures::new(2024, 46_000_000, 19_000_000).unwrap(),
            YearFigures::new(2025, 48_000_000, 20_000_000).unwrap(),
        ])
        .unwrap(),
        net_assets: NetAssets::new(150_000_000).unwrap(),
        sex: if partner == Partner::A {
            Sex::Female
        } else {
            Sex::Male
        },
        birth_year: BirthYear::new(1993).unwrap(),
        allowance_to_parents: AllowanceToParents::None,
        rent_by_transfer: RentByTransfer::From500kTo1m,
        other_transfers: OtherTransfers::None,
        arrears: Arrears {
            national_tax: Check::Clear,
            local_tax: Check::Clear,
            health_insurance: Check::Clear,
        },
    };
    let level = VerifiedLevel::all_checks();
    let coarse = CoarseInput::from_verified(input, &level.checks).unwrap();
    let now = UnixSeconds::now();
    let header = PartnerHeader {
        version: TOKEN_VERSION,
        room_id,
        partner,
        level,
        years_used: 3,
        issued_at: now,
        expires_at: UnixSeconds(now.0 + 7 * 86_400),
    };
    PartnerToken::seal(keys, &header, &coarse, DisclosureChoice::Hold).unwrap()
}

#[test]
fn config_refuses_local_attestation_in_production() {
    let err = Config::from_lookup(|k| match k {
        "VERIFY_ENV" => Some("production".into()),
        "ENCLAVE_ATTESTATION" => Some("local".into()),
        "DATABASE_URL" => Some("postgres://localhost/verify".into()),
        _ => None,
    })
    .unwrap_err();
    assert_eq!(
        err,
        ConfigError::ForbiddenInProduction {
            var: "ENCLAVE_ATTESTATION",
            value: "local",
        }
    );
}

#[test]
fn verify_serve_binary_exits_nonzero_with_local_attestation_in_production() {
    let bin = env!("CARGO_BIN_EXE_verify");
    let output = Command::new(bin)
        .args(["serve", "--port", "0"])
        .env("VERIFY_ENV", "production")
        .env("ENCLAVE_ATTESTATION", "local")
        .env("DATABASE_URL", "postgres://localhost/verify")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "must refuse local attestation in prod"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ENCLAVE_ATTESTATION"),
        "stderr must name ENCLAVE_ATTESTATION, got: {stderr}"
    );
}

#[test]
fn verify_enclave_cli_refuses_local_attestation_in_production() {
    let bin = env!("CARGO_BIN_EXE_verify");
    let output = Command::new(bin)
        .args([
            "enclave",
            "demo",
            "--persona",
            "steady",
            "--persona",
            "rising",
        ])
        .env("VERIFY_ENV", "production")
        .env("ENCLAVE_ATTESTATION", "local")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ENCLAVE_ATTESTATION"),
        "stderr must name ENCLAVE_ATTESTATION, got: {stderr}"
    );
}

#[tokio::test]
async fn http_enclave_refuses_local_policy_in_production_before_connecting() {
    let cfg = EnclaveConfig {
        url: "http://127.0.0.1:1".into(),
        attestation: AttestationPolicy::Local,
    };
    let err = HttpEnclave::connect(&cfg, AppEnv::Production)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, EnclaveError::LocalRefusedInProduction));
}

#[tokio::test]
async fn http_enclave_pins_key_and_runs_session_combine_and_refresh() {
    let srv = start_mock_enclave(false).await;
    let cfg = EnclaveConfig {
        url: format!("http://{}", srv.addr),
        attestation: AttestationPolicy::Local,
    };

    let nitro_cfg = EnclaveConfig {
        url: cfg.url.clone(),
        attestation: AttestationPolicy::Nitro(None),
    };
    let err = HttpEnclave::connect(&nitro_cfg, AppEnv::Development)
        .await
        .err()
        .unwrap();
    assert!(matches!(
        err,
        EnclaveError::Attestation(AttestationError::PolicyMismatch)
    ));

    let client = HttpEnclave::connect(&cfg, AppEnv::Development)
        .await
        .unwrap();
    assert_eq!(client.verifying_key().key_id(), srv.keys.active().key_id());

    let room_id = RoomId::generate();
    let now = UnixSeconds::now();
    let opened = client
        .create_session(&SessionSpec {
            room_id,
            partner: Partner::A,
            level: VerifiedLevel::all_checks(),
            room_expires_at: UnixSeconds(now.0 + 7 * 86_400),
            room_anchor_at: None,
        })
        .await
        .unwrap();
    assert!(opened.expires_at > now);

    let tok_a = sample_token(srv.keys.active(), room_id, Partner::A);
    let tok_b = sample_token(srv.keys.active(), room_id, Partner::B);
    let combined = client
        .combine(&CombineInput {
            token_a: tok_a,
            token_b: tok_b,
            disclosures: Disclosures::NONE,
        })
        .await
        .unwrap();
    assert!(!combined.held);
    let payload = combined
        .report_token
        .verify(client.verifying_key(), UnixSeconds::now())
        .unwrap();
    assert_eq!(payload.room_id, room_id);

    let refreshed = client.refresh(&combined.report_token).await.unwrap();
    let refreshed_payload = refreshed
        .verify(client.verifying_key(), UnixSeconds::now())
        .unwrap();
    assert_eq!(refreshed_payload.room_id, room_id);
}

#[tokio::test]
async fn http_enclave_rejects_tampered_report_token_from_server() {
    let srv = start_mock_enclave(true).await;
    let cfg = EnclaveConfig {
        url: format!("http://{}", srv.addr),
        attestation: AttestationPolicy::Local,
    };
    let client = HttpEnclave::connect(&cfg, AppEnv::Development)
        .await
        .unwrap();
    let room_id = RoomId::generate();
    let tok_a = sample_token(srv.keys.active(), room_id, Partner::A);
    let tok_b = sample_token(srv.keys.active(), room_id, Partner::B);
    let err = client
        .combine(&CombineInput {
            token_a: tok_a,
            token_b: tok_b,
            disclosures: Disclosures::NONE,
        })
        .await
        .unwrap_err();
    assert!(matches!(err, EnclaveError::Token(_)));
}
