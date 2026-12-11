pub mod funnel;
pub mod health;
pub mod room;

use axum::Router;
use axum::middleware;
use axum::routing::get;
use engine::PercentileTable;
use sqlx::PgPool;

pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/api/health", get(health::health))
        .with_state(pool)
}

/// The health check and the room pages, as `verify serve` runs them.
pub fn app(pool: PgPool, table: PercentileTable) -> Router {
    room::wrap(
        router(pool.clone())
            .merge(room::routes(room::Rooms::new(pool.clone(), table)))
            .merge(funnel::routes(pool)),
    )
    .layer(middleware::from_fn(funnel::client_cookie_layer))
}
