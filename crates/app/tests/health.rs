use std::time::Duration;

use serde_json::Value;
use sqlx::postgres::PgPoolOptions;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn get_health(database_url: &str) -> (u16, Value) {
    let pool = PgPoolOptions::new()
        .acquire_timeout(Duration::from_secs(2))
        .connect_lazy(database_url)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, verify::http::router(pool))
            .await
            .unwrap()
    });

    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(b"GET /api/health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).await.unwrap();

    let status = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body = raw.split("\r\n\r\n").nth(1).unwrap();
    (status, serde_json::from_str(body).unwrap())
}

#[tokio::test]
async fn health_is_ok_when_postgres_answers() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL must point at a running Postgres");
    let (status, body) = get_health(&url).await;
    assert_eq!(status, 200);
    assert_eq!(body, serde_json::json!({ "db": "ok" }));
}

#[tokio::test]
async fn health_is_503_when_postgres_is_unreachable() {
    let (status, body) = get_health("postgres://nobody@127.0.0.1:1/none").await;
    assert_eq!(status, 503);
    assert_eq!(body, serde_json::json!({ "db": "error" }));
}
