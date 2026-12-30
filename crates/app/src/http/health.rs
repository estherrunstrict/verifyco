use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::Mutex;

use crate::enclave::EnclaveClient;

const ENCLAVE_HEALTH_CACHE_TTL: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct HealthState {
    pool: PgPool,
    enclave: Option<Arc<dyn EnclaveClient>>,
    enclave_cache: Arc<Mutex<Option<(Instant, bool)>>>,
}

impl HealthState {
    pub fn new(pool: PgPool, enclave: Option<Arc<dyn EnclaveClient>>) -> Self {
        Self {
            pool,
            enclave,
            enclave_cache: Arc::new(Mutex::new(None)),
        }
    }

    async fn check_enclave(&self, client: &Arc<dyn EnclaveClient>) -> bool {
        let now = Instant::now();
        {
            let guard = self.enclave_cache.lock().await;
            if let Some((checked_at, ok)) = *guard
                && now.saturating_duration_since(checked_at) < ENCLAVE_HEALTH_CACHE_TTL
            {
                return ok;
            }
        }
        let ok = client.health_check().await;
        let mut guard = self.enclave_cache.lock().await;
        *guard = Some((Instant::now(), ok));
        ok
    }
}

pub async fn health(State(state): State<HealthState>) -> Response {
    let db_ok = sqlx::query("SELECT 1").execute(&state.pool).await.is_ok();
    let (status, payload) = match &state.enclave {
        None => {
            if db_ok {
                (StatusCode::OK, json!({ "db": "ok" }))
            } else {
                (StatusCode::SERVICE_UNAVAILABLE, json!({ "db": "error" }))
            }
        }
        Some(client) => {
            let enclave_ok = state.check_enclave(client).await;
            let status = if db_ok && enclave_ok {
                StatusCode::OK
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            };
            (
                status,
                json!({
                    "db": if db_ok { "ok" } else { "error" },
                    "enclave": if enclave_ok { "ok" } else { "error" },
                }),
            )
        }
    };
    let mut resp = (status, Json(payload)).into_response();
    let headers = resp.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("https://fairprove.com"),
    );
    headers.insert(
        "access-control-allow-private-network",
        HeaderValue::from_static("true"),
    );
    resp
}
