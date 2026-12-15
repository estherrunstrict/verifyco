pub mod funnel;
pub mod health;
pub mod room;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Router;
use axum::middleware;
use axum::routing::get;
use engine::{CheckKind, PercentileTable};
use sqlx::PgPool;

use crate::enclave::EnclaveClient;

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/health", get(health::health))
        .with_state(pool)
}

/// The health check and the room pages, as `verify serve` runs them without an enclave.
pub fn app(pool: PgPool, table: PercentileTable) -> Router {
    app_with_enclave(pool, table, None, CheckKind::ALL.into_iter().collect())
}

/// The full app with optional attested enclave and configured Clean Pass checks.
pub fn app_with_enclave(
    pool: PgPool,
    table: PercentileTable,
    enclave: Option<Arc<dyn EnclaveClient>>,
    verified_checks: BTreeSet<CheckKind>,
) -> Router {
    room::wrap(
        router(pool.clone())
            .merge(room::routes(room::Rooms::with_enclave(
                pool.clone(),
                table,
                enclave,
                verified_checks,
            )))
            .merge(funnel::routes(pool)),
    )
    .layer(middleware::from_fn(funnel::client_cookie_layer))
}
