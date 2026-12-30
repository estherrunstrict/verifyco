use std::fmt;
use std::time::Duration;

use reqwest::{Client, Method, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::gateway::{
    BoxFuture, CancelRequest, Cancellation, ConfirmRequest, Confirmation, GatewayError,
    GatewayPayment, GatewayPaymentStatus, PaymentGateway, WebhookAuthError, WidgetConfig,
};
use crate::rooms::RoomId;

pub const DEFAULT_API_BASE: &str = "https://api.tosspayments.com";
const CANCEL_REASON: &str = "7일 미완료 방 자동 환불 처리";
const ERROR_MESSAGE_LIMIT: usize = 200;

#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretKey(String);

impl SecretKey {
    pub fn new(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| Self(trimmed.to_owned()))
    }

    pub fn is_test_key(&self) -> bool {
        self.0.starts_with("test_")
    }

    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TossSettings {
    pub secret_key: SecretKey,
    pub client_key: String,
    pub api_base: Url,
}

impl TossSettings {
    pub fn parse(
        secret_key: &str,
        client_key: &str,
        api_base: Option<&str>,
    ) -> Result<Self, String> {
        let api_base = Url::parse(api_base.unwrap_or(DEFAULT_API_BASE))
            .map_err(|e| format!("not a URL: {e}"))?;
        if !matches!(api_base.scheme(), "http" | "https") || api_base.cannot_be_a_base() {
            return Err("expected an http(s) URL".into());
        }
        let client_key = client_key.trim();
        if client_key.is_empty() {
            return Err("empty client key".into());
        }
        Ok(Self {
            secret_key: SecretKey::new(secret_key).ok_or("empty secret key")?,
            client_key: client_key.to_owned(),
            api_base,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PaymentError {
    #[error("amount {actual} does not match the requested {expected}")]
    AmountMismatch { expected: i64, actual: i64 },
    #[error("payment was already processed")]
    AlreadyProcessed,
    #[error("payment was already canceled")]
    AlreadyCanceled,
    #[error("payment was not found")]
    NotFound,
    #[error("the secret key was rejected")]
    InvalidKey,
    #[error("provider unavailable ({code}): {message}")]
    Unavailable { code: String, message: String },
    #[error("provider error ({code}): {message}")]
    Other { code: String, message: String },
}

impl From<PaymentError> for GatewayError {
    fn from(error: PaymentError) -> Self {
        match error {
            PaymentError::InvalidKey => GatewayError::Unauthorized,
            PaymentError::NotFound => GatewayError::NotFound,
            PaymentError::Unavailable { code, message } => {
                GatewayError::Unavailable { code, message }
            }
            PaymentError::AmountMismatch { expected, actual } => GatewayError::Declined {
                code: "AMOUNT_MISMATCH".into(),
                message: format!("expected {expected}, got {actual}"),
            },
            PaymentError::AlreadyProcessed => GatewayError::Declined {
                code: "ALREADY_PROCESSED_PAYMENT".into(),
                message: "payment was already processed".into(),
            },
            PaymentError::AlreadyCanceled => GatewayError::Declined {
                code: "ALREADY_CANCELED_PAYMENT".into(),
                message: "payment was already canceled".into(),
            },
            PaymentError::Other { code, message } => GatewayError::Declined { code, message },
        }
    }
}

#[derive(Deserialize)]
struct ErrorBody {
    code: String,
    #[serde(default)]
    message: String,
}

pub fn classify(status: u16, body: &[u8]) -> PaymentError {
    let transient = status >= 500 || status == 429;
    let Ok(ErrorBody { code, message }) = serde_json::from_slice(body) else {
        return if transient {
            PaymentError::Unavailable {
                code: format!("HTTP_{status}"),
                message: format!("HTTP {status}"),
            }
        } else if status == 404 {
            PaymentError::NotFound
        } else {
            PaymentError::Other {
                code: format!("HTTP_{status}"),
                message: String::new(),
            }
        };
    };
    let short_msg: String = message.chars().take(ERROR_MESSAGE_LIMIT).collect();
    match code.as_str() {
        "ALREADY_PROCESSED_PAYMENT" => PaymentError::AlreadyProcessed,
        "ALREADY_CANCELED_PAYMENT" | "ALREADY_REFUND_PAYMENT" => PaymentError::AlreadyCanceled,
        "NOT_FOUND_PAYMENT" => PaymentError::NotFound,
        "INVALID_API_KEY" | "UNAUTHORIZED_KEY" | "INCORRECT_BASIC_AUTH_FORMAT" => {
            PaymentError::InvalidKey
        }
        "PROVIDER_ERROR"
        | "ALREADY_PROCESSING_REQUEST"
        | "IDEMPOTENT_REQUEST_PROCESSING"
        | "FORBIDDEN_CONSECUTIVE_REQUEST" => PaymentError::Unavailable {
            code,
            message: short_msg,
        },
        _ if transient => PaymentError::Unavailable {
            code,
            message: short_msg,
        },
        _ => PaymentError::Other {
            code,
            message: short_msg,
        },
    }
}

#[derive(Deserialize)]
struct TossPayment {
    #[serde(rename = "paymentKey")]
    payment_key: String,
    #[serde(rename = "orderId")]
    order_id: String,
    status: String,
    #[serde(rename = "totalAmount")]
    total_amount: i64,
}

fn unexpected(what: &str) -> PaymentError {
    PaymentError::Other {
        code: "UNEXPECTED_RESPONSE".into(),
        message: what.into(),
    }
}

fn parse_payment(body: &[u8]) -> Result<TossPayment, PaymentError> {
    serde_json::from_slice(body).map_err(|_| unexpected("payment object did not parse"))
}

fn verify_done(
    payment: TossPayment,
    order_id: &str,
    expected: i64,
) -> Result<Confirmation, PaymentError> {
    if payment.status != "DONE" {
        return Err(unexpected("payment is not DONE"));
    }
    if payment.order_id != order_id {
        return Err(unexpected("payment belongs to another order"));
    }
    if payment.total_amount != expected {
        return Err(PaymentError::AmountMismatch {
            expected,
            actual: payment.total_amount,
        });
    }
    Ok(Confirmation {
        payment_key: payment.payment_key,
        amount_won: payment.total_amount,
    })
}

fn map_status(raw: &str) -> GatewayPaymentStatus {
    match raw {
        "DONE" => GatewayPaymentStatus::Done,
        "CANCELED" | "PARTIAL_CANCELED" => GatewayPaymentStatus::Canceled,
        _ => GatewayPaymentStatus::Aborted,
    }
}

pub struct TossGateway {
    http: Client,
    api_base: Url,
    secret_key: SecretKey,
    widget: WidgetConfig,
}

impl TossGateway {
    pub fn new(settings: &TossSettings) -> Self {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .expect("the TLS backend initializes");
        Self {
            http,
            api_base: settings.api_base.clone(),
            secret_key: settings.secret_key.clone(),
            widget: WidgetConfig {
                client_key: settings.client_key.clone(),
            },
        }
    }

    fn url(&self, segments: &[&str]) -> Url {
        let mut url = self.api_base.clone();
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(segments);
        }
        url
    }

    async fn call(
        &self,
        method: Method,
        segments: &[&str],
        idempotency_key: Option<&str>,
        body: Option<Value>,
    ) -> Result<Vec<u8>, PaymentError> {
        let mut request = self
            .http
            .request(method, self.url(segments))
            .basic_auth(self.secret_key.expose(), None::<&str>);
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|e| {
            let e = e.without_url();
            let reason = if e.is_timeout() {
                "timeout"
            } else if e.is_connect() {
                "connection failed"
            } else {
                "request failed"
            };
            PaymentError::Unavailable {
                code: "TRANSPORT_ERROR".into(),
                message: reason.into(),
            }
        })?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|_| PaymentError::Unavailable {
                code: "TRANSPORT_ERROR".into(),
                message: "response body unreadable".into(),
            })?;
        if status.is_success() {
            Ok(bytes.to_vec())
        } else {
            Err(classify(status.as_u16(), &bytes))
        }
    }

    async fn confirm_payment(&self, request: ConfirmRequest) -> Result<Confirmation, PaymentError> {
        let order_id = request.room_id.0.to_string();
        let body = json!({
            "paymentKey": request.payment_key,
            "orderId": order_id,
            "amount": request.amount_won,
        });
        let confirmed = self
            .call(
                Method::POST,
                &["v1", "payments", "confirm"],
                None,
                Some(body),
            )
            .await;
        match confirmed {
            Ok(bytes) => verify_done(parse_payment(&bytes)?, &order_id, request.amount_won),
            Err(PaymentError::AlreadyProcessed) => {
                let fetched = self
                    .call(
                        Method::GET,
                        &["v1", "payments", &request.payment_key],
                        None,
                        None,
                    )
                    .await
                    .and_then(|bytes| parse_payment(&bytes))
                    .and_then(|p| verify_done(p, &order_id, request.amount_won));
                fetched.map_err(|_| PaymentError::AlreadyProcessed)
            }
            Err(e) => Err(e),
        }
    }

    async fn cancel_payment(&self, request: CancelRequest) -> Result<Cancellation, PaymentError> {
        let canceled = self
            .call(
                Method::POST,
                &["v1", "payments", &request.payment_key, "cancel"],
                Some(&request.idempotency_key),
                Some(json!({
                    "cancelReason": CANCEL_REASON,
                    "cancelAmount": request.amount_won,
                })),
            )
            .await;
        match canceled {
            Ok(bytes) => {
                let payment = parse_payment(&bytes)?;
                if matches!(payment.status.as_str(), "CANCELED" | "PARTIAL_CANCELED") {
                    Ok(Cancellation {
                        amount_won: request.amount_won,
                    })
                } else {
                    Err(unexpected("payment is not CANCELED"))
                }
            }
            Err(PaymentError::AlreadyCanceled) => Ok(Cancellation {
                amount_won: request.amount_won,
            }),
            Err(e) => Err(e),
        }
    }

    async fn fetch_payment(&self, payment_key: &str) -> Result<GatewayPayment, PaymentError> {
        let bytes = self
            .call(Method::GET, &["v1", "payments", payment_key], None, None)
            .await?;
        let payment = parse_payment(&bytes)?;
        let room_id = Uuid::parse_str(payment.order_id.trim())
            .map(RoomId)
            .map_err(|_| unexpected("payment orderId is not a valid room UUID"))?;
        Ok(GatewayPayment {
            room_id,
            payment_key: payment.payment_key,
            amount_won: payment.total_amount,
            status: map_status(&payment.status),
        })
    }
}

impl PaymentGateway for TossGateway {
    fn provider_name(&self) -> &'static str {
        "toss"
    }

    fn confirm(
        &self,
        request: ConfirmRequest,
    ) -> BoxFuture<'_, Result<Confirmation, GatewayError>> {
        Box::pin(async move { Ok(self.confirm_payment(request).await?) })
    }

    fn cancel(&self, request: CancelRequest) -> BoxFuture<'_, Result<Cancellation, GatewayError>> {
        Box::pin(async move { Ok(self.cancel_payment(request).await?) })
    }

    fn fetch(&self, payment_key: &str) -> BoxFuture<'_, Result<GatewayPayment, GatewayError>> {
        let key = payment_key.to_owned();
        Box::pin(async move { Ok(self.fetch_payment(&key).await?) })
    }

    fn verify_webhook(
        &self,
        _signature: Option<&str>,
        body: &[u8],
    ) -> Result<(), WebhookAuthError> {
        // Toss webhooks are verified authoritatively by calling GET /v1/payments/{paymentKey}
        // with our secret key in `process_webhook`; reject non-JSON payloads up front.
        serde_json::from_slice::<Value>(body)
            .ok()
            .filter(Value::is_object)
            .map(|_| ())
            .ok_or(WebhookAuthError::InvalidSignature)
    }

    fn widget(&self) -> Option<&WidgetConfig> {
        Some(&self.widget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(status: u16, code: &str) -> PaymentError {
        classify(
            status,
            json!({ "code": code, "message": "m" })
                .to_string()
                .as_bytes(),
        )
    }

    #[test]
    fn documented_codes_map_to_their_meaning() {
        assert_eq!(
            code(400, "ALREADY_PROCESSED_PAYMENT"),
            PaymentError::AlreadyProcessed
        );
        assert_eq!(
            code(400, "ALREADY_CANCELED_PAYMENT"),
            PaymentError::AlreadyCanceled
        );
        assert_eq!(code(404, "NOT_FOUND_PAYMENT"), PaymentError::NotFound);
        assert_eq!(code(401, "UNAUTHORIZED_KEY"), PaymentError::InvalidKey);
        assert_eq!(code(400, "INVALID_API_KEY"), PaymentError::InvalidKey);
        assert_eq!(
            code(403, "INCORRECT_BASIC_AUTH_FORMAT"),
            PaymentError::InvalidKey
        );
        assert_eq!(
            code(400, "PROVIDER_ERROR"),
            PaymentError::Unavailable {
                code: "PROVIDER_ERROR".into(),
                message: "m".into(),
            }
        );
        assert_eq!(
            code(500, "FAILED_INTERNAL_SYSTEM_PROCESSING"),
            PaymentError::Unavailable {
                code: "FAILED_INTERNAL_SYSTEM_PROCESSING".into(),
                message: "m".into(),
            }
        );
        assert_eq!(
            code(403, "REJECT_CARD_PAYMENT"),
            PaymentError::Other {
                code: "REJECT_CARD_PAYMENT".into(),
                message: "m".into(),
            }
        );
    }

    #[test]
    fn an_unparseable_body_is_retryable_only_on_server_errors() {
        assert!(matches!(
            classify(502, b"<html>"),
            PaymentError::Unavailable { .. }
        ));
        assert!(matches!(classify(404, b"<html>"), PaymentError::NotFound));
        assert!(matches!(
            classify(400, b"<html>"),
            PaymentError::Other { .. }
        ));
    }

    #[test]
    fn a_done_payment_must_match_order_and_amount() {
        let payment = |status: &str, order: &str, total: i64| TossPayment {
            payment_key: "k".into(),
            order_id: order.into(),
            status: status.into(),
            total_amount: total,
        };
        assert!(verify_done(payment("DONE", "o", 9_900), "o", 9_900).is_ok());
        assert_eq!(
            verify_done(payment("DONE", "o", 1_000), "o", 9_900),
            Err(PaymentError::AmountMismatch {
                expected: 9_900,
                actual: 1_000,
            })
        );
        assert!(verify_done(payment("DONE", "x", 9_900), "o", 9_900).is_err());
        assert!(verify_done(payment("IN_PROGRESS", "o", 9_900), "o", 9_900).is_err());
    }

    #[test]
    fn the_secret_key_never_prints() {
        let settings = TossSettings::parse("test_sk_secret", "test_gck_x", None).unwrap();
        assert!(!format!("{settings:?}").contains("test_sk_secret"));
    }

    #[test]
    fn a_path_key_is_percent_encoded() {
        let settings = TossSettings::parse("k", "c", None).unwrap();
        let gateway = TossGateway::new(&settings);
        assert_eq!(
            gateway.url(&["v1", "payments", "a/b c", "cancel"]).as_str(),
            "https://api.tosspayments.com/v1/payments/a%2Fb%20c/cancel"
        );
    }
}
