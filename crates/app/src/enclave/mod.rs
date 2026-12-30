use std::time::Duration;

use enclave::{
    AttestationDocument, AttestationError, AttestationNonce, AttestationPolicy, BoxFuture,
    CombineOutput, Disclosures, PartnerToken, PinnedKey, ReportPayload, ReportToken, SessionId,
    SessionSpec, TokenError, UnixSeconds, verify_attestation,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode, Uri, header};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::config::{AppEnv, EnclaveConfig};

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const INTERNAL_TOKEN_HEADER: &str = "x-enclave-token";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedSession {
    pub session_id: SessionId,
    pub expires_at: UnixSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CombineInput {
    pub token_a: PartnerToken,
    pub token_b: PartnerToken,
    pub disclosures: Disclosures,
}

#[derive(Debug, Error)]
pub enum EnclaveError {
    #[error("ENCLAVE_ATTESTATION=local is refused when VERIFY_ENV=production")]
    LocalRefusedInProduction,
    #[error("invalid enclave url")]
    InvalidUrl,
    #[error("enclave attestation failed: {0}")]
    Attestation(#[from] AttestationError),
    #[error("enclave token verification failed: {0}")]
    Token(#[from] TokenError),
    #[error("enclave rejected request ({status}): {code}")]
    Rejected { status: u16, code: String },
    #[error("enclave transport error")]
    Transport,
    #[error("enclave returned malformed response")]
    Malformed,
}

/// The app's only door to the enclave (Appendix E). Exposes only app-side calls, never browser
/// identity or answers routes.
pub trait EnclaveClient: Send + Sync {
    fn create_session<'a>(
        &'a self,
        spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>>;

    fn create_web_session<'a>(
        &'a self,
        spec: &'a SessionSpec,
        _return_url: &'a str,
        _approvals_per_person: u8,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        self.create_session(spec)
    }

    fn combine<'a>(
        &'a self,
        input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<CombineOutput, EnclaveError>>;

    fn combine_verified<'a>(
        &'a self,
        input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<(CombineOutput, ReportPayload), EnclaveError>> {
        Box::pin(async move {
            let out = self.combine(input).await?;
            let payload = out
                .report_token
                .verify(self.verifying_key(), UnixSeconds::now())?;
            Ok((out, payload))
        })
    }

    fn refresh<'a>(
        &'a self,
        token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>>;

    fn refresh_verified<'a>(
        &'a self,
        token: &'a ReportToken,
        now: UnixSeconds,
    ) -> BoxFuture<'a, Result<(ReportToken, ReportPayload), EnclaveError>> {
        Box::pin(async move {
            let refreshed = self.refresh(token).await?;
            let payload = refreshed.verify(self.verifying_key(), now)?;
            Ok((refreshed, payload))
        })
    }

    fn verifying_key(&self) -> &PinnedKey;

    fn health_check<'a>(&'a self) -> BoxFuture<'a, bool> {
        Box::pin(async { true })
    }
}

pub(crate) type PooledHttp = Client<HttpConnector, Full<Bytes>>;

pub(crate) fn pooled_http_client() -> PooledHttp {
    let mut connector = HttpConnector::new();
    connector.set_nodelay(true);
    connector.enforce_http(true);
    connector.set_connect_timeout(Some(Duration::from_secs(2)));
    Client::builder(TokioExecutor::new())
        .pool_idle_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(32)
        .build(connector)
}

#[derive(Deserialize)]
struct ErrorWire {
    error: String,
}

#[derive(Serialize)]
struct WebSessionRequestWire<'a> {
    room_id: enclave::RoomId,
    partner: enclave::Partner,
    level: &'a enclave::VerifiedLevel,
    room_expires_at: UnixSeconds,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_anchor_at: Option<UnixSeconds>,
    return_url: &'a str,
    approvals_per_person: u8,
}

#[derive(Deserialize)]
struct SessionCreatedWire {
    session_id: SessionId,
    expires_at: UnixSeconds,
}

#[derive(Serialize)]
struct CombineRequestWire<'a> {
    token_a: &'a PartnerToken,
    token_b: &'a PartnerToken,
    disclosures: Disclosures,
}

#[derive(Serialize)]
struct RefreshRequestWire<'a> {
    report_token: &'a ReportToken,
}

#[derive(Deserialize)]
struct RefreshResponseWire {
    report_token: ReportToken,
}

pub struct HttpEnclave {
    base_url: String,
    http: PooledHttp,
    pinned: PinnedKey,
    internal_token: Option<Zeroizing<String>>,
}

impl HttpEnclave {
    pub async fn connect(config: &EnclaveConfig, env: AppEnv) -> Result<Self, EnclaveError> {
        let internal_token = std::env::var("ENCLAVE_INTERNAL_TOKEN")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(Zeroizing::new);
        Self::connect_with_token(config, env, internal_token).await
    }

    pub async fn connect_with_token(
        config: &EnclaveConfig,
        env: AppEnv,
        internal_token: Option<Zeroizing<String>>,
    ) -> Result<Self, EnclaveError> {
        if env == AppEnv::Production && config.attestation == AttestationPolicy::Local {
            return Err(EnclaveError::LocalRefusedInProduction);
        }
        let base_url = normalize_base_url(&config.url)?;
        let http = pooled_http_client();
        let nonce = AttestationNonce::generate();
        let path = format!("/v1/attestation?nonce={}", nonce.to_hex());
        let (status, body) = send_request_with_token(
            &http,
            &base_url,
            Method::GET,
            &path,
            None,
            internal_token.as_deref().map(String::as_str),
        )
        .await?;
        if status != StatusCode::OK {
            return Err(parse_rejection(status, &body));
        }
        let doc: AttestationDocument =
            serde_json::from_slice(&body).map_err(|_| EnclaveError::Malformed)?;
        let pinned = verify_attestation(&doc, &config.attestation, &nonce)?;
        Ok(Self {
            base_url,
            http,
            pinned,
            internal_token,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub(crate) fn http(&self) -> &PooledHttp {
        &self.http
    }

    async fn post_session(&self, payload: Vec<u8>) -> Result<OpenedSession, EnclaveError> {
        let (status, body) = send_request_with_token(
            &self.http,
            &self.base_url,
            Method::POST,
            "/v1/sessions",
            Some(payload),
            self.internal_token.as_deref().map(String::as_str),
        )
        .await?;
        if status != StatusCode::CREATED {
            return Err(parse_rejection(status, &body));
        }
        let created: SessionCreatedWire =
            serde_json::from_slice(&body).map_err(|_| EnclaveError::Malformed)?;
        Ok(OpenedSession {
            session_id: created.session_id,
            expires_at: created.expires_at,
        })
    }
}

impl EnclaveClient for HttpEnclave {
    fn create_session<'a>(
        &'a self,
        spec: &'a SessionSpec,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async move {
            let payload = serde_json::to_vec(spec).map_err(|_| EnclaveError::Malformed)?;
            self.post_session(payload).await
        })
    }

    fn create_web_session<'a>(
        &'a self,
        spec: &'a SessionSpec,
        return_url: &'a str,
        approvals_per_person: u8,
    ) -> BoxFuture<'a, Result<OpenedSession, EnclaveError>> {
        Box::pin(async move {
            let payload = serde_json::to_vec(&WebSessionRequestWire {
                room_id: spec.room_id,
                partner: spec.partner,
                level: &spec.level,
                room_expires_at: spec.room_expires_at,
                room_anchor_at: spec.room_anchor_at,
                return_url,
                approvals_per_person,
            })
            .map_err(|_| EnclaveError::Malformed)?;
            self.post_session(payload).await
        })
    }

    fn combine<'a>(
        &'a self,
        input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<CombineOutput, EnclaveError>> {
        Box::pin(async move { self.combine_verified(input).await.map(|(out, _)| out) })
    }

    fn combine_verified<'a>(
        &'a self,
        input: &'a CombineInput,
    ) -> BoxFuture<'a, Result<(CombineOutput, ReportPayload), EnclaveError>> {
        Box::pin(async move {
            let payload = serde_json::to_vec(&CombineRequestWire {
                token_a: &input.token_a,
                token_b: &input.token_b,
                disclosures: input.disclosures,
            })
            .map_err(|_| EnclaveError::Malformed)?;
            let (status, body) = send_request_with_token(
                &self.http,
                &self.base_url,
                Method::POST,
                "/v1/combine",
                Some(payload),
                self.internal_token.as_deref().map(String::as_str),
            )
            .await?;
            if status != StatusCode::OK {
                return Err(parse_rejection(status, &body));
            }
            let out: CombineOutput =
                serde_json::from_slice(&body).map_err(|_| EnclaveError::Malformed)?;
            let verified = out.report_token.verify(&self.pinned, UnixSeconds::now())?;
            Ok((out, verified))
        })
    }

    fn refresh<'a>(
        &'a self,
        token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, EnclaveError>> {
        Box::pin(async move {
            self.refresh_verified(token, UnixSeconds::now())
                .await
                .map(|(tok, _)| tok)
        })
    }

    fn refresh_verified<'a>(
        &'a self,
        token: &'a ReportToken,
        now: UnixSeconds,
    ) -> BoxFuture<'a, Result<(ReportToken, ReportPayload), EnclaveError>> {
        Box::pin(async move {
            let payload = serde_json::to_vec(&RefreshRequestWire {
                report_token: token,
            })
            .map_err(|_| EnclaveError::Malformed)?;
            let (status, body) = send_request_with_token(
                &self.http,
                &self.base_url,
                Method::POST,
                "/v1/refresh",
                Some(payload),
                self.internal_token.as_deref().map(String::as_str),
            )
            .await?;
            if status != StatusCode::OK {
                return Err(parse_rejection(status, &body));
            }
            let resp: RefreshResponseWire =
                serde_json::from_slice(&body).map_err(|_| EnclaveError::Malformed)?;
            let verified = resp.report_token.verify(&self.pinned, now)?;
            Ok((resp.report_token, verified))
        })
    }

    fn verifying_key(&self) -> &PinnedKey {
        &self.pinned
    }

    fn health_check<'a>(&'a self) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            matches!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    send_request(&self.http, &self.base_url, Method::GET, "/v1/health", None),
                )
                .await,
                Ok(Ok((StatusCode::OK, _)))
            )
        })
    }
}

pub(crate) fn normalize_base_url(raw: &str) -> Result<String, EnclaveError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let uri: Uri = trimmed.parse().map_err(|_| EnclaveError::InvalidUrl)?;
    if uri.scheme_str() != Some("http") || uri.authority().is_none() {
        return Err(EnclaveError::InvalidUrl);
    }
    Ok(trimmed.to_owned())
}

pub(crate) async fn send_request(
    client: &PooledHttp,
    base_url: &str,
    method: Method,
    path_and_query: &str,
    json_body: Option<Vec<u8>>,
) -> Result<(StatusCode, Bytes), EnclaveError> {
    send_request_with_token(client, base_url, method, path_and_query, json_body, None).await
}

pub(crate) async fn send_request_with_token(
    client: &PooledHttp,
    base_url: &str,
    method: Method,
    path_and_query: &str,
    json_body: Option<Vec<u8>>,
    internal_token: Option<&str>,
) -> Result<(StatusCode, Bytes), EnclaveError> {
    let uri: Uri = format!("{base_url}{path_and_query}")
        .parse()
        .map_err(|_| EnclaveError::InvalidUrl)?;
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(tok) = internal_token {
        builder = builder.header(INTERNAL_TOKEN_HEADER, tok);
    }
    let body = match json_body {
        Some(bytes) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Full::new(Bytes::from(bytes))
        }
        None => Full::new(Bytes::new()),
    };
    let req = builder.body(body).map_err(|_| EnclaveError::Malformed)?;
    tokio::time::timeout(REQUEST_TIMEOUT, async {
        let resp = client
            .request(req)
            .await
            .map_err(|_| EnclaveError::Transport)?;
        let status = resp.status();
        let collected = Limited::new(resp.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|_| EnclaveError::Malformed)?;
        Ok((status, collected.to_bytes()))
    })
    .await
    .map_err(|_| EnclaveError::Transport)?
}

pub(crate) fn parse_rejection(status: StatusCode, body: &[u8]) -> EnclaveError {
    let code = serde_json::from_slice::<ErrorWire>(body)
        .map(|e| e.error)
        .unwrap_or_else(|_| "unknown_error".to_owned());
    EnclaveError::Rejected {
        status: status.as_u16(),
        code,
    }
}
