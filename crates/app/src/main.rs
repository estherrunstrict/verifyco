#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use verify::cli::bench::BenchTarget;
use verify::config::Config;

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
        #[arg(long, default_value_t = 3000)]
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
    /// Time a code path.
    Bench {
        #[command(subcommand)]
        target: verify::cli::bench::BenchTarget,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Command::Engine(args) => return verify::cli::engine::run(args),
        Command::Table(args) => return verify::cli::table::run(args),
        Command::Bench { target } if !target.needs_database() => {
            return verify::cli::bench::run(target);
        }
        Command::Serve { .. } | Command::Migrate | Command::Room(_) | Command::Bench { .. } => {}
    }
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(err) => {
            eprintln!("verify: {err}");
            return ExitCode::FAILURE;
        }
    };
    let result = match cli.command {
        Command::Serve { port } => serve(&config, port).await,
        Command::Migrate => migrate(&config).await,
        Command::Room(args) => verify::cli::room::run(&config, args).await,
        Command::Bench {
            target: BenchTarget::Room { rooms },
        } => verify::cli::room::bench(&config, rooms).await,
        Command::Engine(_) | Command::Table(_) | Command::Bench { .. } => {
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
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy(&config.database_url)
}

async fn serve(config: &Config, port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let app = verify::http::router(pool(config)?);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    eprintln!("verify: listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn migrate(config: &Config) -> Result<(), Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new().connect(&config.database_url).await?;
    let applied = verify::migrate(&pool).await?;
    eprintln!("verify: {applied} migrations applied");
    Ok(())
}
