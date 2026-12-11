//! `verify room ...`: drive a room from the shell, as V4's pages will from the browser.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::cli::engine::DEFAULT_TABLE;
use crate::config::Config;
use crate::rooms::state::BaseLevel;
use crate::rooms::{
    Compute, ComputeError, Computed, EngineCompute, ParticipantToken, Partner, PartnerInput,
    RoomId, RoomKey, RoomStore, VerificationLevel,
};

/// The perf rule for the second submit.
const BENCH_P95_LIMIT: Duration = Duration::from_millis(30);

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
    /// A verification module on top of the base level. Phase 0 has none.
    #[arg(long = "module")]
    modules: Vec<String>,
}

impl LevelArgs {
    fn level(&self) -> Result<VerificationLevel, String> {
        VerificationLevel::from_names(self.level.as_str(), &self.modules)
    }
}

#[derive(Subcommand)]
enum RoomCommand {
    /// Create a room and print its id, key, both participant tokens, and the invite path.
    Create {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Submit one partner's input. FILE is a partner input, or a couple fixture with "a" and "b".
    Submit {
        room_id: Uuid,
        #[arg(long)]
        partner: Partner,
        /// The partner's participant token, as `create` printed it.
        #[arg(long)]
        token: String,
        /// The room key from the invite link's fragment.
        #[arg(long)]
        key: String,
        #[command(flatten)]
        level: LevelArgs,
        file: PathBuf,
    },
    /// Expire every room still unopened 7 days after creation.
    Expire,
    /// Print a room's status, level, whether an input is sealed, and its events. No values.
    Show { room_id: Uuid },
    /// Add rooms with events for the funnel, on a test database only.
    Seed(crate::cli::stats::SeedArgs),
}

/// Stands in for the engine in commands that never compute, so they run without the table.
struct NoTable;

impl Compute for NoTable {
    fn compute(&self, _: &PartnerInput, _: &PartnerInput) -> Result<Computed, ComputeError> {
        Err(ComputeError::Other(
            "this command does not load the percentile table",
        ))
    }
}

/// The store the room commands use: Postgres from DATABASE_URL and, for commands that compute,
/// the engine over the table at TABLE_PATH, or the synthetic table when it is unset.
async fn open_store(
    config: &Config,
    computes: bool,
) -> Result<RoomStore, Box<dyn std::error::Error>> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .try_init();
    let compute: Arc<dyn Compute> = if computes {
        let table = std::env::var_os("TABLE_PATH")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_TABLE), PathBuf::from);
        Arc::new(EngineCompute::from_file(&table)?)
    } else {
        Arc::new(NoTable)
    };
    let pool = PgPoolOptions::new().connect(&config.database_url).await?;
    Ok(RoomStore::new(pool, compute))
}

pub async fn run(config: &Config, args: RoomArgs) -> Result<(), Box<dyn std::error::Error>> {
    let computes = matches!(args.command, RoomCommand::Submit { .. });
    let store = open_store(config, computes).await?;
    match args.command {
        RoomCommand::Create { level } => {
            let invite = store.create(&level.level()?).await?;
            println!("room_id {}", invite.room_id.0);
            println!("key {}", invite.key.to_hex());
            println!("token_a {}", invite.token_a.to_hex());
            println!("token_b {}", invite.token_b.to_hex());
            println!(
                "invite /r/{}#{}",
                invite.token_b.to_hex(),
                invite.key.to_hex()
            );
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
            let outcome = store
                .submit(
                    RoomId(room_id),
                    partner,
                    &token,
                    &key,
                    level.level()?,
                    &input,
                )
                .await?;
            println!("{} -> {}", outcome.from, outcome.to);
        }
        RoomCommand::Expire => {
            let expired = store.expire_due(OffsetDateTime::now_utc()).await?;
            println!("expired {expired}");
        }
        RoomCommand::Show { room_id } => {
            let view = store
                .show(RoomId(room_id))
                .await?
                .ok_or_else(|| format!("no room {room_id}"))?;
            println!("status {}", view.status);
            println!("level {}", view.level);
            println!(
                "sealed_input {}",
                view.sealed_by.map_or("none", Partner::as_str)
            );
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
        RoomCommand::Seed(args) => crate::cli::stats::seed(store.pool(), &args).await?,
    }
    Ok(())
}

/// Reads a partner input from `path`. A couple fixture holding both partners under "a" and "b"
/// gives the named partner's half.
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

/// `verify bench room`: opens `rooms` rooms and prints the p95 of the second submit, which
/// decrypts, computes with the engine, stores the results, and deletes the ciphertext.
pub async fn bench(config: &Config, rooms: usize) -> Result<(), Box<dyn std::error::Error>> {
    let store = open_store(config, true).await?;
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
    let mut ids = Vec::with_capacity(rooms);
    let mut timings = Vec::with_capacity(rooms);
    for i in 0..rooms {
        let invite = store.create(&level).await?;
        ids.push(invite.room_id.0);
        store
            .submit(
                invite.room_id,
                Partner::A,
                &invite.token_a,
                &invite.key,
                level.clone(),
                &input(150_000_000 + i as i64 * 100_000, "female", 1994)?,
            )
            .await?;
        let b = input(90_000_000 - i as i64 * 100_000, "male", 1993)?;
        let started = Instant::now();
        store
            .submit(
                invite.room_id,
                Partner::B,
                &invite.token_b,
                &invite.key,
                level.clone(),
                &b,
            )
            .await?;
        timings.push(started.elapsed());
    }
    sqlx::query("DELETE FROM rooms WHERE id = ANY($1)")
        .bind(&ids)
        .execute(store.pool())
        .await?;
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
    if p95 > BENCH_P95_LIMIT {
        return Err(format!(
            "p95 {:.2} ms exceeds {} ms",
            ms(p95),
            BENCH_P95_LIMIT.as_millis()
        )
        .into());
    }
    println!("pass: p95 within {} ms", BENCH_P95_LIMIT.as_millis());
    Ok(())
}
