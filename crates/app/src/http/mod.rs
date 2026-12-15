pub mod funnel;
pub mod health;
pub mod pay;
pub mod room;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;
use engine::{CheckKind, PercentileTable};
use sqlx::PgPool;

use crate::config::{DEFAULT_FAKE_WEBHOOK_SECRET, DEFAULT_VERIFIED_PRICE_WON};
use crate::enclave::EnclaveClient;
use crate::payments::fake::FakeGateway;
use crate::payments::gateway::PaymentGateway;

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/health", get(health::health))
        .with_state(pool)
}

pub fn app(pool: PgPool, table: PercentileTable) -> Router {
    app_with_enclave(pool, table, None, CheckKind::ALL.into_iter().collect())
}

pub fn app_with_enclave(
    pool: PgPool,
    table: PercentileTable,
    enclave: Option<Arc<dyn EnclaveClient>>,
    verified_checks: BTreeSet<CheckKind>,
) -> Router {
    let gateway: Arc<dyn PaymentGateway> =
        Arc::new(FakeGateway::new(pool.clone(), DEFAULT_FAKE_WEBHOOK_SECRET));
    app_with_services(
        pool,
        table,
        enclave,
        verified_checks,
        gateway,
        DEFAULT_VERIFIED_PRICE_WON,
    )
}

pub fn app_with_services(
    pool: PgPool,
    table: PercentileTable,
    enclave: Option<Arc<dyn EnclaveClient>>,
    verified_checks: BTreeSet<CheckKind>,
    gateway: Arc<dyn PaymentGateway>,
    verified_price_won: i64,
) -> Router {
    room::wrap(
        router(pool.clone())
            .merge(room::routes(room::Rooms::with_enclave(
                pool.clone(),
                table,
                enclave,
                verified_checks,
            )))
            .merge(pay::routes(pay::PayState {
                pool: pool.clone(),
                gateway,
                verified_price_won,
            }))
            .merge(funnel::routes(pool)),
    )
    .layer(middleware::from_fn(funnel::client_cookie_layer))
}
