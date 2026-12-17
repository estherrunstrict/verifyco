# Verify.co Deployment Runbook (P13)

This directory contains production deployment manifests for three hosting topologies, all keeping database and computation in Korea (Seoul, `ap-northeast-2`) with zero raw-data persistence.

## Invariants

1. **Binary + table move together.** Always deploy and roll back `verify` alongside its matching `tables/kosis-2026.json` (`Dockerfile.app` bundles both in one image; `release.sh` switches both atomically under `/opt/verifyco/current`).
2. **Enclave writes nothing to disk and keeps no logs.** `verify-enclave` runs with `read_only: true` / `ReadOnlyPaths=/` and embeds its percentile table at compile time.
3. **Production fails closed.** When `VERIFY_ENV=production`, `verify serve` refuses `PAYMENT_GATEWAY=fake`, `test_*` Toss keys, `ENCLAVE_ATTESTATION=local`, non-HTTPS origins, and empty `TRUSTED_PROXIES`. `verify-enclave` refuses `--provider fake`, `--provider codef-sandbox`, and `--keys ephemeral`.
4. **Separate secret scopes.** Keep `DATABASE_URL` and `TOSS_SECRET_KEY` in `app.env` (mode `0600`, `root:verify`) and `CODEF_*` credentials strictly in `enclave.env` (mode `0600`, `root:enclave`).

---

## Option A: Railway + Supabase Seoul (Fastest Low-Cost Launch)

1. Provision PostgreSQL 17 in Supabase Seoul (`ap-northeast-2`, auto-RLS enabled) and copy the Session Pooler TLS URL (`?sslmode=require`).
2. Run migrations once from a trusted machine:
   ```bash
   DATABASE_URL="postgres://..." ./verify migrate
   ```
3. Create two Railway services from this repository:
   - **App service:** Uses `deploy/railway.toml` (`deploy/Dockerfile.app`). Set variables from `deploy/staging.env.example` (staging) or `deploy/production.env.example` (production). Point `ENCLAVE_URL` at the private Railway URL of the enclave service.
   - **Enclave service:** Set Dockerfile path to `deploy/Dockerfile.enclave`. Provide `CODEF_*` variables only on this service.
4. Confirm health:
   ```bash
   curl -fsS https://<your-app-domain>/api/health
   # {"db":"ok"}
   ```

---

## Option B: Seoul VPS + Docker Compose + Caddy (Automatic HTTPS)

Only Caddy binds ports `80` and `443`. Both `app` and `enclave` listen strictly on the internal `172.30.0.0/24` bridge network, and `enclave` mounts read-only with `logging: driver: none`.

```bash
cd deploy
cp staging.env.example app.env && chmod 600 app.env
# Create enclave.env with CODEF_* variables and chmod 600 enclave.env
# Create .env with APP_DOMAIN, AUTH_DOMAIN, ACME_EMAIL, ENCLAVE_PROVIDER
docker compose -f compose.yml up -d --build
curl -fsS https://${APP_DOMAIN}/api/health
```

---

## Option C: Linux Host + systemd + Atomic Rollback

1. Install units and secret files (`chmod 600` owned by `root:verify` and `root:enclave`):
   ```bash
   sudo install -m 644 deploy/verify.service /etc/systemd/system/
   sudo install -m 644 deploy/verify-enclave.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable verify-enclave.service verify.service
   ```
2. Validate manifests locally or in CI:
   ```bash
   ./deploy/release.sh --check
   ```
3. Deploy a tagged release bundle (`verify`, `verify-enclave`, `tables/kosis-2026.json`) atomically:
   ```bash
   sudo ./deploy/release.sh deploy verifyco-v0.1.0-linux-x86_64.tar.gz
   ```
4. Roll back atomically if needed:
   ```bash
   sudo ./deploy/release.sh rollback
   ```

---

## Operations & Alerting

- **Refund failure alert:** Monitor `verify-app` logs (`journalctl -u verify-app` or your log sink) for `refund failed` and inspect/retry via:
  ```bash
  verify refunds list --failed
  verify refunds retry <payment_id>
  ```
- **Toss Payments webhook:** Register `https://<your-app-domain>/api/pay/webhook` in the Toss Payments Developer Console (`PAYMENT_STATUS_CHANGED`). Every webhook is verified authoritatively via `GET /v1/payments/{paymentKey}`.
- **Go-live checklist:** Confirm `/privacy`, `/terms`, and `/refund` carry lawyer-reviewed text (Gate G3), Toss live keys are active (Gate G5), `RESULT_RETENTION_DAYS` is set, and a 2-phone KakaoTalk in-app browser test preserves `#key.peer` across app switching.
