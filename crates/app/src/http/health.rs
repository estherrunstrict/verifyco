use axum::Json;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use sqlx::PgPool;

pub async fn health(State(pool): State<PgPool>) -> Response {
    let (status, payload) = match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => (StatusCode::OK, json!({ "db": "ok" })),
        Err(_) => (StatusCode::SERVICE_UNAVAILABLE, json!({ "db": "error" })),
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
