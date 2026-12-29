# syntax=docker/dockerfile:1.7

ARG RUST_IMAGE=rust:1-slim-bookworm
ARG RUNTIME_IMAGE=debian:bookworm-slim

FROM ${RUST_IMAGE} AS builder
WORKDIR /src

RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY migrations/ ./migrations/
COPY tables/ ./tables/
COPY fixtures/provider/ ./fixtures/provider/

RUN cargo build --release --locked --bin verify

FROM ${RUNTIME_IMAGE} AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home --shell /usr/sbin/nologin verify

WORKDIR /app
# Bundle the binary and its matching percentile table in the same image so upgrades and
# rollbacks always move both together.
COPY --from=builder /src/target/release/verify /usr/local/bin/verify
COPY --chown=verify:verify tables/kosis-2026.json /app/tables/kosis-2026.json
COPY --chown=verify:verify tables/market/current.toml /app/tables/market/current.toml

USER verify
ENV BIND_HOST=0.0.0.0 \
    PORT=3000 \
    TABLE_PATH=/app/tables/kosis-2026.json \
    MARKET_PATH=/app/tables/market/current.toml

EXPOSE 3000

HEALTHCHECK --interval=15s --timeout=3s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:${PORT}/api/health || exit 1

ENTRYPOINT ["/usr/local/bin/verify"]
CMD ["serve"]
