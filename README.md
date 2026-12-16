# Verify.co

Verify.co is a couple financial workspace in Rust (`crates/engine`, `crates/enclave`, `crates/enclave-server`, and `crates/app`). Start with [`docs/brief.md`](docs/brief.md), [`docs/plan.md`](docs/plan.md), [`docs/plan-phase1.md`](docs/plan-phase1.md), and [`tables/README.md`](tables/README.md).

## Running tests locally

You need the Rust toolchain from `rust-toolchain.toml`, Postgres 17, `cargo-nextest`, and `cargo-deny`.

1. Point `DATABASE_URL` at a running Postgres, for example `export DATABASE_URL=postgres://localhost/verify`.
2. Grant `CREATEDB` to that role so `#[sqlx::test]` can create and drop per-test databases cleanly (`ALTER ROLE <user> CREATEDB;`).
3. Run `scripts/check.sh`. It executes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo nextest run`, and `cargo deny check`.

## Booting the Phase 1 local stack

Export variables from `.env.example` before running local services.

1. Run database migrations:
   ```sh
   cargo run -p verify -- migrate
   ```
2. Start the enclave server on `127.0.0.1:4000`:
   ```sh
   cargo run -p verify-enclave -- serve --provider fake --app-origin http://127.0.0.1:3000
   ```
3. Start the web app on `127.0.0.1:3000` with `TABLE_PATH=tables/kosis-2026.json`, `ENCLAVE_URL=http://127.0.0.1:4000`, `ENCLAVE_ATTESTATION=local`, and `PAYMENT_GATEWAY=fake`:
   ```sh
   cargo run -p verify -- serve --port 3000
   ```
4. Open `http://127.0.0.1:3000` in a browser. Setting `VERIFY_ENV=production` refuses development stand-ins (`fake` gateway/provider, `local` attestation, `ephemeral` keys, missing `TRUSTED_PROXIES`, or non-HTTPS `PUBLIC_ORIGIN`, `ENCLAVE_ORIGIN`, and `APP_ORIGIN`).
