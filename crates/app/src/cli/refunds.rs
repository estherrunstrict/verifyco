use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::config::{Config, PaymentSetup};
use crate::http::pay::{self, PayState};
use crate::payments;
use crate::payments::confirm::{ConfirmInput, confirm_payment};
use crate::payments::fake::{
    DEFAULT_FAULT_CODE, FakeGateway, WEBHOOK_SIGNATURE_HEADER, sign_webhook,
};
use crate::payments::gateway::{PaymentGateway, PaymentId};
use crate::payments::refund::{RetryOutcome, list_payments, retry_refund};
use crate::rooms::{RoomId, RoomStore, VerificationLevel};

const WEBHOOK_BENCH_P95_LIMIT: Duration = Duration::from_millis(50);

#[derive(Args)]
pub struct RefundsArgs {
    /// List only REFUND_FAILED payments.
    #[arg(long)]
    failed: bool,
    #[command(subcommand)]
    command: Option<RefundsCommand>,
}

#[derive(Subcommand)]
enum RefundsCommand {
    /// Retry one failed or due refund using its original idempotency key.
    Retry { payment_id: Uuid },
    /// Toggle the fake payment gateway's cancel fault switch in the database.
    Fault {
        #[command(subcommand)]
        action: FaultAction,
    },
}

#[derive(Subcommand)]
enum FaultAction {
    /// Make fake cancel calls fail. Without --count, stays enabled until `fault off`.
    On {
        #[arg(long, default_value = DEFAULT_FAULT_CODE)]
        code: String,
        #[arg(long)]
        count: Option<i32>,
    },
    /// Disable the fake cancel fault switch.
    Off,
    /// Show the current fake cancel fault state.
    Status,
}

pub async fn run(config: &Config, args: RefundsArgs) -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let pool = PgPoolOptions::new().connect(&config.database_url).await?;
    match args.command {
        None => {
            let rows = list_payments(&pool, args.failed).await?;
            if rows.is_empty() {
                if args.failed {
                    println!("no failed refunds");
                } else {
                    println!("no payments");
                }
                return Ok(());
            }
            for row in rows {
                let code = row.last_error_code.as_deref().unwrap_or("-");
                let refunded = row
                    .refunded_amount_won
                    .map_or_else(|| "-".to_owned(), |v| v.to_string());
                println!(
                    "{} room={} status={} attempts={} code={} amount={} refunded={}",
                    row.id.0,
                    row.room_id.0,
                    row.status,
                    row.attempts,
                    code,
                    row.amount_won,
                    refunded
                );
            }
        }
        Some(RefundsCommand::Retry { payment_id }) => {
            let gateway = payments::build_gateway(&config.payment, &pool);
            let outcome = retry_refund(
                &pool,
                gateway.as_ref(),
                PaymentId(payment_id),
                OffsetDateTime::now_utc(),
            )
            .await?;
            match outcome {
                RetryOutcome::Refunded { attempts } => {
                    println!("refunded {payment_id} attempts={attempts}");
                }
                RetryOutcome::AlreadyRefunded => {
                    println!("already_refunded {payment_id}");
                }
                RetryOutcome::StillFailed { attempts, code } => {
                    return Err(format!(
                        "refund failed payment={payment_id} attempts={attempts} code={code}"
                    )
                    .into());
                }
            }
        }
        Some(RefundsCommand::Fault { action }) => {
            if !matches!(config.payment, PaymentSetup::Fake { .. }) {
                return Err("fault switch is only available with PAYMENT_GATEWAY=fake".into());
            }
            match action {
                FaultAction::On { code, count } => {
                    if let Some(n) = count
                        && n <= 0
                    {
                        return Err("--count must be positive".into());
                    }
                    FakeGateway::set_cancel_fault(&pool, true, count, &code).await?;
                    match count {
                        Some(n) => println!("fake cancel fault on count={n} code={code}"),
                        None => println!("fake cancel fault on code={code}"),
                    }
                }
                FaultAction::Off => {
                    FakeGateway::set_cancel_fault(&pool, false, None, DEFAULT_FAULT_CODE).await?;
                    println!("fake cancel fault off");
                }
                FaultAction::Status => match FakeGateway::cancel_fault_status(&pool).await? {
                    Some(status) if status.enabled => {
                        let rem = status
                            .remaining
                            .map_or_else(|| "until-off".to_owned(), |n| n.to_string());
                        println!(
                            "fake cancel fault on remaining={rem} code={}",
                            status.error_code
                        );
                    }
                    _ => println!("fake cancel fault off"),
                },
            }
        }
    }
    Ok(())
}

pub async fn bench_pay(config: &Config, webhooks: usize) -> Result<(), Box<dyn std::error::Error>> {
    let PaymentSetup::Fake { webhook_secret } = &config.payment else {
        return Err("verify bench pay requires PAYMENT_GATEWAY=fake".into());
    };
    let webhooks = webhooks.max(1);
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&config.database_url)
        .await?;
    let gateway: Arc<dyn PaymentGateway> =
        Arc::new(FakeGateway::new(pool.clone(), webhook_secret.clone()));

    let store = RoomStore::new(pool.clone(), Arc::new(BenchNoCompute));
    let level = VerificationLevel::verified(config.verified_checks.iter().copied());
    let invite = store.create(&level).await?;
    let payment_key = format!("bench-pk-{}", Uuid::new_v4());
    confirm_payment(
        &pool,
        gateway.as_ref(),
        config.verified_price_won,
        ConfirmInput {
            room_id: invite.room_id,
            payment_key: payment_key.clone(),
            amount_won: config.verified_price_won,
        },
    )
    .await?;

    let app = pay::routes(PayState {
        pool: pool.clone(),
        gateway,
        verified_price_won: config.verified_price_won,
        service_hours: None,
        rate_limiter: None,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let url = format!("http://{addr}/api/pay/webhook");
    let run_tag = Uuid::new_v4();
    let mut event_ids = Vec::with_capacity(webhooks);
    let mut timings = Vec::with_capacity(webhooks);

    let bench_result: Result<(), Box<dyn std::error::Error>> = async {
        for i in 0..webhooks {
            let event_id = format!("bench-{run_tag}-{i}");
            let body = serde_json::to_vec(&json!({
                "event_id": event_id,
                "payment_key": payment_key,
            }))?;
            let sig = sign_webhook(webhook_secret, &body);
            event_ids.push(event_id);

            let req = Request::builder()
                .method(Method::POST)
                .uri(&url)
                .header("content-type", "application/json")
                .header(WEBHOOK_SIGNATURE_HEADER, sig)
                .body(Full::new(Bytes::from(body)))?;
            let started = Instant::now();
            let resp = client.request(req).await?;
            let status = resp.status();
            let _ = resp.into_body().collect().await?;
            timings.push(started.elapsed());
            if status != StatusCode::OK {
                return Err(format!("webhook bench returned HTTP {status}").into());
            }
        }
        Ok(())
    }
    .await;

    server.abort();
    cleanup_bench(&pool, invite.room_id, &payment_key, &event_ids).await?;
    bench_result?;

    timings.sort();
    let at =
        |q: f64| timings[((timings.len() as f64 * q).ceil() as usize).clamp(1, timings.len()) - 1];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let p50 = at(0.50);
    let p95 = at(0.95);
    let max = at(1.0);
    println!(
        "pay webhooks over {webhooks} deliveries: p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        ms(p50),
        ms(p95),
        ms(max),
    );
    if p95 > WEBHOOK_BENCH_P95_LIMIT {
        return Err(format!(
            "p95 {:.2} ms exceeds {} ms",
            ms(p95),
            WEBHOOK_BENCH_P95_LIMIT.as_millis()
        )
        .into());
    }
    println!(
        "pass: p95 within {} ms",
        WEBHOOK_BENCH_P95_LIMIT.as_millis()
    );
    Ok(())
}

async fn cleanup_bench(
    pool: &sqlx::PgPool,
    room_id: RoomId,
    payment_key: &str,
    event_ids: &[String],
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM payment_webhooks WHERE event_id = ANY($1)")
        .bind(event_ids)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM fake_gateway_calls WHERE payment_key = $1")
        .bind(payment_key)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM rooms WHERE id = $1")
        .bind(room_id.0)
        .execute(pool)
        .await?;
    Ok(())
}

struct BenchNoCompute;

impl crate::rooms::Compute for BenchNoCompute {
    fn check(
        &self,
        _: &crate::rooms::Submission,
        _: &crate::rooms::CheckContext,
    ) -> Result<VerificationLevel, crate::rooms::ComputeError> {
        Err(crate::rooms::ComputeError::Other("bench pay only"))
    }

    fn compute<'a>(
        &'a self,
        _: &'a crate::rooms::Submission,
        _: &'a crate::rooms::Submission,
        _: enclave::Disclosures,
    ) -> enclave::BoxFuture<'a, Result<crate::rooms::Outcome, crate::rooms::ComputeError>> {
        Box::pin(async { Err(crate::rooms::ComputeError::Other("bench pay only")) })
    }
}
