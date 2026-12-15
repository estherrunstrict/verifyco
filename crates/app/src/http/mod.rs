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

use crate::config::{
    DEFAULT_APPROVALS_PER_PERSON, DEFAULT_FAKE_WEBHOOK_SECRET, DEFAULT_VERIFIED_PRICE_WON,
};
use crate::enclave::EnclaveClient;
use crate::payments::fake::FakeGateway;
use crate::payments::gateway::PaymentGateway;

pub struct AppServices {
    pub enclave: Option<Arc<dyn EnclaveClient>>,
    pub enclave_origin: Option<String>,
    pub public_origin: Option<String>,
    pub verified_checks: BTreeSet<CheckKind>,
    pub gateway: Arc<dyn PaymentGateway>,
    pub verified_price_won: i64,
    pub approvals_per_person: u8,
}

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
    app_with_options(
        pool,
        table,
        AppServices {
            enclave,
            enclave_origin: None,
            public_origin: None,
            verified_checks,
            gateway,
            verified_price_won,
            approvals_per_person: DEFAULT_APPROVALS_PER_PERSON,
        },
    )
}

pub fn app_with_options(pool: PgPool, table: PercentileTable, services: AppServices) -> Router {
    room::wrap(
        router(pool.clone())
            .merge(room::routes(room::Rooms::with_options(
                pool.clone(),
                table,
                room::RoomsOptions {
                    enclave: services.enclave,
                    enclave_origin: services.enclave_origin,
                    public_origin: services.public_origin,
                    verified_checks: services.verified_checks,
                    verified_price_won: services.verified_price_won,
                    approvals_per_person: services.approvals_per_person,
                },
            )))
            .merge(pay::routes(pay::PayState {
                pool: pool.clone(),
                gateway: services.gateway,
                verified_price_won: services.verified_price_won,
            }))
            .merge(funnel::routes(pool)),
    )
    .layer(middleware::from_fn(funnel::client_cookie_layer))
}
