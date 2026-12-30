pub mod a2a;
pub mod funnel;
pub mod health;
pub mod kakao;
pub mod limit;
pub mod mcp;
pub mod pay;
pub mod room;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::routing::get;
use axum::{Extension, Router, middleware};
use engine::{CheckKind, PercentileTable};
use sqlx::PgPool;

use crate::config::{
    DEFAULT_APPROVALS_PER_PERSON, DEFAULT_ENCLAVE_DAILY_CAP, DEFAULT_FAKE_WEBHOOK_SECRET,
    DEFAULT_RESULT_RETENTION_DAYS, DEFAULT_VERIFIED_PRICE_WON, KakaoConfig, ServiceHours,
};
use crate::enclave::EnclaveClient;
use crate::http::funnel::TrustedProxies;
use crate::http::limit::RateLimiter;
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
    pub trusted_proxies: TrustedProxies,
    pub enclave_daily_cap: u64,
    pub result_retention_days: u32,
    pub rate_limiter: Option<Arc<RateLimiter>>,
}

pub fn router(pool: PgPool) -> Router {
    router_with_enclave(pool, None)
}

pub fn router_with_enclave(pool: PgPool, enclave: Option<Arc<dyn EnclaveClient>>) -> Router {
    Router::new()
        .route("/api/health", get(health::health))
        .with_state(health::HealthState::new(pool, enclave))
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
            trusted_proxies: TrustedProxies::empty(),
            enclave_daily_cap: DEFAULT_ENCLAVE_DAILY_CAP,
            result_retention_days: DEFAULT_RESULT_RETENTION_DAYS,
            rate_limiter: None,
        },
    )
}

pub fn app_with_options(pool: PgPool, table: PercentileTable, services: AppServices) -> Router {
    app_with_kakao(pool, table, services, KakaoConfig::default())
}

pub fn app_with_kakao(
    pool: PgPool,
    table: PercentileTable,
    services: AppServices,
    kakao_config: KakaoConfig,
) -> Router {
    app_with_config(pool, table, services, kakao_config, None)
}

pub fn app_with_config(
    pool: PgPool,
    table: PercentileTable,
    services: AppServices,
    kakao_config: KakaoConfig,
    service_hours: Option<ServiceHours>,
) -> Router {
    let hsts = services
        .public_origin
        .as_deref()
        .is_some_and(|origin| origin.starts_with("https://"));
    let rate_limiter = services
        .rate_limiter
        .unwrap_or_else(|| Arc::new(RateLimiter::new(services.enclave_daily_cap)));
    let trusted_proxies = services.trusted_proxies;
    let public_origin = services.public_origin.clone();
    let alimtalk = Arc::new(kakao::AlimtalkQueue::new(kakao_config.clone()));
    let a2a_state = a2a::A2aState::new(
        pool.clone(),
        table.clone(),
        services.enclave.clone(),
        services.enclave_origin.clone(),
        services.public_origin.clone(),
        services.verified_checks.clone(),
        Arc::clone(&rate_limiter),
    );
    let market = crate::table::market::MarketHandle::load_or_embedded();
    let mcp_state = mcp::McpState::new(
        pool.clone(),
        table.clone(),
        market.clone(),
        services.enclave.clone(),
        services.enclave_origin.clone(),
        services.public_origin.clone(),
        services.verified_checks.clone(),
        services.verified_price_won,
        Arc::clone(&rate_limiter),
    )
    .with_service_hours(service_hours);
    let kakao_state = kakao::KakaoState::new(
        pool.clone(),
        table.clone(),
        services.enclave.clone(),
        services.public_origin.clone(),
        services.verified_checks.clone(),
        services.verified_price_won,
        Arc::clone(&rate_limiter),
        kakao_config.clone(),
        Arc::clone(&alimtalk),
    );
    room::wrap(
        router_with_enclave(pool.clone(), services.enclave.clone())
            .merge(a2a::routes(a2a_state))
            .merge(mcp::routes(mcp_state))
            .merge(kakao::routes(kakao_state))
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
                    result_retention_days: services.result_retention_days,
                    rate_limiter: Arc::clone(&rate_limiter),
                    kakao_js_key: kakao_config.js_key,
                    alimtalk: Some(alimtalk),
                    gateway: Some(services.gateway.clone()),
                    market: Some(market),
                    service_hours,
                },
            )))
            .merge(pay::routes(pay::PayState {
                pool: pool.clone(),
                gateway: services.gateway,
                verified_price_won: services.verified_price_won,
                service_hours,
                rate_limiter: Some(rate_limiter),
            }))
            .merge(funnel::routes(pool)),
        hsts,
        public_origin,
    )
    .layer(middleware::from_fn_with_state(
        hsts,
        funnel::client_cookie_layer,
    ))
    .layer(Extension(trusted_proxies))
}
