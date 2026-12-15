use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use enclave::{EnclaveKeys, KeyRing};
use engine::PercentileTable;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use zeroize::Zeroizing;

use crate::api::{self, EnclaveState};

const EMBEDDED_TABLE: &str = include_str!("../../../tables/kosis-2026.json");

pub enum KeySource {
    Ephemeral,
    File(String),
}

pub fn load_keys(source: &KeySource) -> Result<KeyRing, &'static str> {
    match source {
        KeySource::Ephemeral => Ok(KeyRing::single(EnclaveKeys::ephemeral())),
        KeySource::File(path) => {
            let bytes = Zeroizing::new(std::fs::read(path).map_err(|_| "key_file_unreadable")?);
            let keys = EnclaveKeys::from_json_bytes(&bytes).map_err(|_| "key_file_invalid")?;
            Ok(KeyRing::single(keys))
        }
    }
}

pub fn load_table(path: Option<&Path>) -> Result<PercentileTable, &'static str> {
    match path {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|_| "table_unreadable")?;
            serde_json::from_str(&text).map_err(|_| "table_invalid")
        }
        None => serde_json::from_str(EMBEDDED_TABLE).map_err(|_| "table_invalid"),
    }
}

pub async fn serve(listen: SocketAddr, state: Arc<EnclaveState>) -> Result<(), &'static str> {
    let listener = TcpListener::bind(listen).await.map_err(|_| "bind_failed")?;
    let bound = listener.local_addr().map_err(|_| "bind_failed")?;
    eprintln!("verify-enclave: listening on http://{bound}");

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else {
                    continue;
                };
                let _ = stream.set_nodelay(true);
                let io = TokioIo::new(stream);
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    let service = service_fn(move |req| api::route(Arc::clone(&state), req));
                    let _ = http1::Builder::new()
                        .keep_alive(true)
                        .serve_connection(io, service)
                        .await;
                });
            }
        }
    }
}
