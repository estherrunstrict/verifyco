use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use enclave::{EnclaveKeys, KeyRing, SessionStore};
use engine::PercentileTable;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::api::{self, EnclaveState, WebSessions};

const EMBEDDED_TABLE: &str = include_str!("../../../tables/kosis-2026.json");
const SWEEP_INTERVAL: Duration = Duration::from_secs(30);

struct AbortOnDrop(JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn spawn_sweep(
    sessions: Arc<SessionStore>,
    web_sessions: Arc<WebSessions>,
    period: Duration,
) -> AbortOnDrop {
    AbortOnDrop(tokio::spawn(async move {
        let mut interval = tokio::time::interval(period);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        loop {
            interval.tick().await;
            let _ = sessions.evict_expired();
            web_sessions.evict_expired(enclave::UnixSeconds::now());
        }
    }))
}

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
    let _sweep = spawn_sweep(
        Arc::clone(&state.sessions),
        Arc::clone(&state.web_sessions),
        SWEEP_INTERVAL,
    );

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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use enclave::{Clock, FakeProvider, Partner, RoomId, SessionSpec, UnixSeconds, VerifiedLevel};

    use super::*;

    struct TestClock(AtomicI64);

    impl Clock for TestClock {
        fn now(&self) -> UnixSeconds {
            UnixSeconds(self.0.load(Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn sweep_task_evicts_expired_sessions_and_aborts_on_drop() {
        let table = Arc::new(load_table(None).unwrap());
        let clock = Arc::new(TestClock(AtomicI64::new(1_797_331_200)));
        let sessions = Arc::new(SessionStore::with_clock(
            Arc::new(FakeProvider::new()),
            table,
            SessionStore::DEFAULT_LIMITS,
            clock.clone(),
        ));

        let (_, expires_at) = sessions
            .create(SessionSpec {
                room_id: RoomId::generate(),
                partner: Partner::A,
                level: VerifiedLevel::all_checks(),
                room_expires_at: UnixSeconds(1_797_331_200 + 86_400),
            })
            .unwrap();
        assert_eq!(sessions.active_count(), 1);

        let sweep = spawn_sweep(
            Arc::clone(&sessions),
            Arc::new(WebSessions::new()),
            Duration::from_millis(20),
        );

        clock.0.store(expires_at.0, Ordering::SeqCst);
        for _ in 0..50 {
            if sessions.active_count() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(sessions.active_count(), 0);

        let (_, next_expires_at) = sessions
            .create(SessionSpec {
                room_id: RoomId::generate(),
                partner: Partner::B,
                level: VerifiedLevel::all_checks(),
                room_expires_at: UnixSeconds(expires_at.0 + 86_400),
            })
            .unwrap();
        drop(sweep);

        clock.0.store(next_expires_at.0, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(sessions.active_count(), 1);
    }
}
