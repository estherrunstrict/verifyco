use std::sync::Arc;

use enclave::{
    Answers, AttestationNonce, AuthMethod, CombineError, DisclosureChoice, Disclosures,
    FakeProvider, Identity, KeyRing, PartnerToken, ProviderError, ReportToken, Secret,
    SessionError, SessionId, SessionSpec, SessionStore, TokenError, UnixSeconds, combine, refresh,
};
use engine::{NetAssets, PercentileTable};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::dev;

const MAX_BODY_BYTES: usize = 64 * 1024;

pub struct EnclaveState {
    pub keys: Arc<KeyRing>,
    pub table: Arc<PercentileTable>,
    pub sessions: Arc<SessionStore>,
    pub report_ttl_secs: i64,
    pub dev_fake: Option<Arc<FakeProvider>>,
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Serialize)]
struct SessionCreatedBody {
    session_id: SessionId,
    expires_at: UnixSeconds,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRequest {
    identity: Identity,
    method: AuthMethod,
}

#[derive(Serialize)]
struct AuthResponse {
    handle: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswersRequest {
    #[serde(flatten)]
    answers: Answers,
    net_assets: NetAssets,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DisclosureRequest {
    choice: DisclosureChoice,
}

#[derive(Serialize)]
struct TokenResponse {
    partner_token: PartnerToken,
    header: enclave::PartnerHeader,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CombineRequest {
    token_a: PartnerToken,
    token_b: PartnerToken,
    #[serde(default)]
    disclosures: Disclosures,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshRequest {
    report_token: ReportToken,
}

#[derive(Serialize)]
struct RefreshResponse {
    report_token: ReportToken,
}

pub async fn route(
    state: Arc<EnclaveState>,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let response = dispatch(state, req).await;
    Ok(with_security_headers(response))
}

async fn dispatch(state: Arc<EnclaveState>, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().map(str::to_owned);

    if method == Method::GET && path == "/v1/health" {
        return json_static(StatusCode::OK, r#"{"status":"ok"}"#);
    }

    if method == Method::GET && path == "/v1/attestation" {
        let Some(nonce_hex) = query.as_deref().and_then(|q| query_param(q, "nonce")) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_nonce");
        };
        let Some(nonce) = AttestationNonce::parse_hex(nonce_hex) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_nonce");
        };
        let doc = state.keys.active().attest_local(&nonce, UnixSeconds::now());
        return json_reply(StatusCode::OK, &doc);
    }

    if let Some(rest) = path.strip_prefix("/dev/") {
        let Some(fake) = state.dev_fake.as_deref() else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        let Some((action, handle)) = rest.split_once('/') else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        if handle.contains('/') {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        }
        let body = match read_body(req).await {
            Ok(b) => b,
            Err(resp) => return resp,
        };
        return dev::handle(fake, &method, action, handle, &body);
    }

    if method != Method::POST {
        return error_reply(StatusCode::NOT_FOUND, "not_found");
    }

    let body = match read_body(req).await {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    let now = UnixSeconds::now();

    if path == "/v1/sessions" {
        let Ok(spec) = serde_json::from_slice::<SessionSpec>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        return match state.sessions.create(spec) {
            Ok((session_id, expires_at)) => json_reply(
                StatusCode::CREATED,
                &SessionCreatedBody {
                    session_id,
                    expires_at,
                },
            ),
            Err(err) => session_error_reply(err),
        };
    }

    if path == "/v1/combine" {
        let Ok(req) = serde_json::from_slice::<CombineRequest>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        return match combine(
            &state.keys,
            &state.table,
            &req.token_a,
            &req.token_b,
            req.disclosures,
            state.report_ttl_secs,
            now,
        ) {
            Ok(out) => json_reply(StatusCode::OK, &out),
            Err(err) => combine_error_reply(err),
        };
    }

    if path == "/v1/refresh" {
        let Ok(req) = serde_json::from_slice::<RefreshRequest>(&body) else {
            return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
        };
        return match refresh(&state.keys, &req.report_token, state.report_ttl_secs, now) {
            Ok(report_token) => json_reply(StatusCode::OK, &RefreshResponse { report_token }),
            Err(err) => combine_error_reply(err),
        };
    }

    if let Some(rest) = path.strip_prefix("/v1/sessions/") {
        let Some((id_hex, action)) = rest.split_once('/') else {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        };
        if action.contains('/') {
            return error_reply(StatusCode::NOT_FOUND, "not_found");
        }
        let Some(sid) = SessionId::parse_hex(id_hex) else {
            return error_reply(StatusCode::NOT_FOUND, "session_not_found");
        };
        return match action {
            "auth" => {
                let Ok(req) = serde_json::from_slice::<AuthRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                match state
                    .sessions
                    .start_auth(&sid, Secret::new(req.identity), req.method)
                    .await
                {
                    Ok(handle) => json_reply(
                        StatusCode::OK,
                        &AuthResponse {
                            handle: handle.to_string(),
                        },
                    ),
                    Err(err) => session_error_reply(err),
                }
            }
            "answers" => {
                let Ok(req) = serde_json::from_slice::<AnswersRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                match state
                    .sessions
                    .set_answers(&sid, req.answers, req.net_assets)
                {
                    Ok(()) => json_static(StatusCode::OK, r#"{"ok":true}"#),
                    Err(err) => session_error_reply(err),
                }
            }
            "finish" => {
                drop(body);
                match state.sessions.finish(&sid).await {
                    Ok(preview) => json_reply(StatusCode::OK, &preview),
                    Err(err) => session_error_reply(err),
                }
            }
            "disclosure" => {
                let Ok(req) = serde_json::from_slice::<DisclosureRequest>(&body) else {
                    return error_reply(StatusCode::BAD_REQUEST, "invalid_request");
                };
                drop(body);
                match state.sessions.set_disclosure(&sid, req.choice) {
                    Ok(()) => json_static(StatusCode::OK, r#"{"ok":true}"#),
                    Err(err) => session_error_reply(err),
                }
            }
            "token" => match state.sessions.issue_token(&sid, state.keys.active()) {
                Ok((partner_token, header)) => json_reply(
                    StatusCode::OK,
                    &TokenResponse {
                        partner_token,
                        header,
                    },
                ),
                Err(err) => session_error_reply(err),
            },
            _ => error_reply(StatusCode::NOT_FOUND, "not_found"),
        };
    }

    error_reply(StatusCode::NOT_FOUND, "not_found")
}

async fn read_body(req: Request<Incoming>) -> Result<Zeroizing<Vec<u8>>, Response<Full<Bytes>>> {
    let limited = Limited::new(req.into_body(), MAX_BODY_BYTES);
    match limited.collect().await {
        Ok(collected) => Ok(Zeroizing::new(collected.to_bytes().to_vec())),
        Err(_) => Err(error_reply(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
        )),
    }
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn session_error_reply(err: SessionError) -> Response<Full<Bytes>> {
    let status = match err {
        SessionError::NotFound => StatusCode::NOT_FOUND,
        SessionError::Expired | SessionError::RoomExpired => StatusCode::GONE,
        SessionError::CapacityReached => StatusCode::SERVICE_UNAVAILABLE,
        SessionError::InvalidSpec => StatusCode::BAD_REQUEST,
        SessionError::AlreadyStarted
        | SessionError::AuthNotStarted
        | SessionError::AnswersRequired
        | SessionError::AlreadyFinished
        | SessionError::DisclosureRequired
        | SessionError::NotFlagged
        | SessionError::InvalidState => StatusCode::CONFLICT,
        SessionError::Provider(ProviderError::Cancelled) => StatusCode::CONFLICT,
        SessionError::Provider(ProviderError::TimedOut) => StatusCode::REQUEST_TIMEOUT,
        SessionError::Provider(ProviderError::NotFound) => StatusCode::NOT_FOUND,
        SessionError::Provider(ProviderError::Unavailable) => StatusCode::SERVICE_UNAVAILABLE,
        SessionError::Provider(ProviderError::Malformed { .. }) => StatusCode::BAD_GATEWAY,
        SessionError::Convert(_) | SessionError::Coarse(_) | SessionError::MissingSegment => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        SessionError::Token(tok) => token_status(tok),
    };
    error_reply(status, err.code())
}

fn combine_error_reply(err: CombineError) -> Response<Full<Bytes>> {
    let status = match err {
        CombineError::Token(tok) => token_status(tok),
        CombineError::InvalidTtl => StatusCode::BAD_REQUEST,
        CombineError::RoomMismatch
        | CombineError::SamePartner
        | CombineError::LevelMismatch
        | CombineError::NotFlagged
        | CombineError::HeldNotRefreshable => StatusCode::CONFLICT,
        CombineError::MissingSegment | CombineError::YearsSpan => StatusCode::UNPROCESSABLE_ENTITY,
    };
    error_reply(status, err.code())
}

fn token_status(err: TokenError) -> StatusCode {
    match err {
        TokenError::Malformed | TokenError::WrongKind => StatusCode::BAD_REQUEST,
        TokenError::UnknownKey | TokenError::InvalidSignature | TokenError::DecryptFailed => {
            StatusCode::UNAUTHORIZED
        }
        TokenError::Expired => StatusCode::GONE,
        TokenError::CheckMismatch => StatusCode::CONFLICT,
    }
}

fn json_static(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("valid response")
}

fn json_reply<T: Serialize>(status: StatusCode, value: &T) -> Response<Full<Bytes>> {
    match serde_json::to_vec(value) {
        Ok(bytes) => Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(bytes)))
            .expect("valid response"),
        Err(_) => error_reply(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
    }
}

fn error_reply(status: StatusCode, code: &'static str) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(&ErrorBody { error: code }).expect("fixed error serializes");
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(bytes)))
        .expect("valid response")
}

fn with_security_headers(mut response: Response<Full<Bytes>>) -> Response<Full<Bytes>> {
    let headers = response.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(header::HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    response
}
