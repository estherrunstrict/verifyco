# Verify.co

The couple calculator: a Rust workspace with the tier and synergy engine (`crates/engine`) and the web app and `verify` CLI (`crates/app`). The product brief is [`docs/brief.md`](docs/brief.md), the plan is [`docs/plan.md`](docs/plan.md), and the percentile tables are described in [`tables/README.md`](tables/README.md).

## Running tests locally

You need the Rust toolchain from `rust-toolchain.toml`, Postgres 17, `cargo-nextest`, and `cargo-deny`.

1. Point `DATABASE_URL` at a running Postgres, for example `export DATABASE_URL=postgres:///verify?host=/tmp`.
2. Give that Postgres user the right to create databases. The tests marked `#[sqlx::test]` create a fresh database for each test and drop it after, so a user without `CREATEDB` makes them fail. Grant it with `ALTER ROLE <user> CREATEDB;`.
3. Run `scripts/check.sh`. It runs `cargo fmt --check`, `cargo clippy`, `cargo nextest run`, and `cargo deny check`, the same as CI.
