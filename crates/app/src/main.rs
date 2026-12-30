#![forbid(unsafe_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use engine::PercentileTable;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use verify::cli::bench::BenchTarget;
use verify::config::Config;
use verify::enclave::{EnclaveClient, HttpEnclave};
use verify::payments;
use verify::payments::gateway::PaymentGateway;
use verify::payments::refund::{RefundPolicy, sweep_due};
use verify::rooms::{DispatchCompute, EngineCompute, RoomStore};

#[derive(Parser)]
#[command(name = "verify", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the web server.
    Serve {
        #[arg(long, env = "BIND_HOST", default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
        host: IpAddr,
        #[arg(long, env = "PORT", default_value_t = 3000)]
        port: u16,
    },
    /// Apply pending database migrations.
    Migrate,
    /// Print both private results and the shared report for a couple fixture.
    Engine(verify::cli::engine::EngineArgs),
    /// Create, submit to, expire, and inspect couple rooms.
    Room(verify::cli::room::RoomArgs),
    /// Build and check the MDIS percentile table.
    Table(verify::cli::table::TableArgs),
    /// Print the invite funnel: rooms created, opened within 7 days, the accept rate, and more.
    Stats(verify::cli::stats::StatsArgs),
    /// Inspect payments and retry failed refunds.
    Refunds(verify::cli::refunds::RefundsArgs),
    /// Drive, verify tokens against, and benchmark the enclave stand-in.
    Enclave(verify::cli::enclave::EnclaveArgs),
    /// Run a local stdio Model Context Protocol (MCP) bridge to FairProve's MCP server.
    Mcp(verify::cli::mcp::McpArgs),
    /// Time a code path.
    Bench {
        #[command(subcommand)]
        target: verify::cli::bench::BenchTarget,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Engine(ref args) => return verify::cli::engine::run(args),
        Command::Table(ref args) => return verify::cli::table::run(args),
        Command::Enclave(args) => {
            return match verify::cli::enclave::run(args).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("verify: {err}");
                    ExitCode::FAILURE
                }
            };
        }
        Command::Mcp(args) => return verify::cli::mcp::run(args).await,
        Command::Bench { ref target } if !target.needs_database() => {
            return verify::cli::bench::run(target);
        }
        Command::Serve { .. }
        | Command::Migrate
        | Command::Room(_)
        | Command::Stats(_)
        | Command::Refunds(_)
        | Command::Bench { .. } => {}
    }
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("verify: {err}");
            return ExitCode::FAILURE;
        }
    };
    let result = match cli.command {
        Command::Serve { host, port } => serve(&config, host, port).await,
        Command::Migrate => migrate(&config).await,
        Command::Room(args) => verify::cli::room::run(&config, args).await,
        Command::Stats(args) => verify::cli::stats::run(&config, args).await,
        Command::Refunds(args) => verify::cli::refunds::run(&config, args).await,
        Command::Bench {
            target: BenchTarget::Room { rooms, level },
        } => verify::cli::room::bench(&config, rooms, level).await,
        Command::Bench {
            target: BenchTarget::Pay { webhooks },
        } => verify::cli::refunds::bench_pay(&config, webhooks).await,
        Command::Engine(_)
        | Command::Table(_)
        | Command::Enclave(_)
        | Command::Mcp(_)
        | Command::Bench { .. } => {
            unreachable!("handled before the config loads")
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("verify: {err}");
            ExitCode::FAILURE
        }
    }
}

fn pool(config: &Config) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(config.db_max_connections)
        .min_connections(1)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_secs(300))
        .max_lifetime(Duration::from_secs(1800))
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                sqlx::query("SET statement_timeout = '10s'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_lazy(&config.database_url)
}

fn serve_table() -> Result<PercentileTable, Box<dyn std::error::Error>> {
    let path = std::env::var_os("TABLE_PATH")
        .filter(|v| !v.is_empty())
        .ok_or("TABLE_PATH is not set")?;
    let path = std::path::Path::new(&path);
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?)
}

async fn serve(config: &Config, host: IpAddr, port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .try_init();
    let pool = pool(config)?;
    let table = serve_table()?;
    let enclave: Option<Arc<dyn EnclaveClient>> = match &config.enclave {
        Some(enclave_cfg) => {
            let client = HttpEnclave::connect(enclave_cfg, config.env).await?;
            tracing::info!(key_id = %client.verifying_key().key_id(), "enclave attested");
            Some(Arc::new(client))
        }
        None => {
            tracing::warn!("ENCLAVE_URL is not set; verified rooms are disabled");
            None
        }
    };
    let gateway = payments::build_gateway(&config.payment, &pool);
    let compute = Arc::new(DispatchCompute::new(
        Arc::new(EngineCompute::new(table.clone())),
        enclave.clone(),
    ));
    let store = RoomStore::new(pool.clone(), compute);
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let sweep_handle = tokio::spawn(sweep(
        store,
        gateway.clone(),
        config.result_retention(),
        config.sweep_interval(),
        RefundPolicy::with_backoff(config.refund_backoff()),
        shutdown_rx,
    ));
    let pool_for_close = pool.clone();
    let app = verify::http::app_with_config(
        pool,
        table,
        verify::http::AppServices {
            enclave,
            enclave_origin: config.enclave_origin.clone(),
            public_origin: config.public_origin.clone(),
            verified_checks: config.verified_checks.clone(),
            gateway,
            verified_price_won: config.verified_price_won,
            approvals_per_person: config.approvals_per_person,
            trusted_proxies: config.trusted_proxies.clone(),
            enclave_daily_cap: config.enclave_daily_cap,
            result_retention_days: config.result_retention_days,
            rate_limiter: None,
        },
        config.kakao.clone(),
        config.service_hours,
    );
    let addr = SocketAddr::from((host, port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("verify: listening on http://{addr}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    })
    .await?;
    if let Err(err) = sweep_handle.await {
        tracing::error!(error = %err, "sweep task join failed");
    }
    pool_for_close.close().await;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                let _ = sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

async fn sweep(
    store: RoomStore,
    gateway: Arc<dyn PaymentGateway>,
    retention: time::Duration,
    interval: Duration,
    refund_policy: RefundPolicy,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            res = shutdown.changed() => {
                if res.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            _ = tick.tick() => {}
        }
        let now = OffsetDateTime::now_utc();
        match store.expire_due(now).await {
            Ok(0) => {}
            Ok(expired) => tracing::info!(expired, "expired overdue rooms"),
            Err(err) => tracing::error!(error = %err, "expiring overdue rooms failed"),
        }
        match sweep_due(store.pool(), gateway.as_ref(), &refund_policy, now).await {
            Ok(report) if report.refunded == 0 && report.failed == 0 => {}
            Ok(report) => tracing::info!(
                refunded = report.refunded,
                failed = report.failed,
                "processed due refunds"
            ),
            Err(err) => tracing::error!(error = %err, "processing due refunds failed"),
        }
        match store.sweep_retention(now, retention).await {
            Ok(0) => {}
            Ok(swept) => tracing::info!(swept, "swept expired room results"),
            Err(err) => tracing::error!(error = %err, "sweeping room results failed"),
        }
        let webhook_cutoff = now - time::Duration::days(90);
        if let Err(err) = sqlx::query("DELETE FROM payment_webhooks WHERE received_at < $1")
            .bind(webhook_cutoff)
            .execute(store.pool())
            .await
        {
            tracing::error!(error = %err, "pruning old payment webhooks failed");
        }
        if *shutdown.borrow() {
            break;
        }
    }
}

async fn migrate(config: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new().connect(&config.database_url).await?;
    let applied = verify::migrate(&pool).await?;
    eprintln!("verify: {applied} migrations applied");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_parses_default_loopback_and_explicit_host_port() {
        let default_cli = Cli::try_parse_from(["verify", "serve"]).unwrap();
        assert!(matches!(
            default_cli.command,
            Command::Serve {
                host: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 3000,
            }
        ));

        let bound_cli =
            Cli::try_parse_from(["verify", "serve", "--host", "0.0.0.0", "--port", "8080"])
                .unwrap();
        assert!(matches!(
            bound_cli.command,
            Command::Serve {
                host: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                port: 8080,
            }
        ));
    }
}
