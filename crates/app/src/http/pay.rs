use std::sync::Arc;

use askama::Template;
use axum::body::Bytes;
use axum::extract::rejection::QueryRejection;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::config::ServiceHours;
use crate::http::funnel::ClientAddr;
use crate::http::limit::{RateLimiter, api_limit_response};
use crate::payments::confirm::{
    ConfirmError, ConfirmInput, Confirmed, WebhookError, WebhookOutcome, confirm_payment,
    process_webhook,
};
use crate::payments::fake::WEBHOOK_SIGNATURE_HEADER;
use crate::payments::gateway::PaymentGateway;
use crate::rooms::state::{BaseLevel, Partner, RoomStatus, is_expirable, is_overdue};
use crate::rooms::{ParticipantToken, RoomId, expire_room_in};

const CONFIRM_BODY_LIMIT: usize = 4 * 1024;
const WEBHOOK_BODY_LIMIT: usize = 64 * 1024;
const TOSS_CHECKOUT_CSP: &str = "default-src 'self'; \
    script-src 'self' https://js.tosspayments.com https://*.tosspayments.com; \
    style-src 'self' 'unsafe-inline' https://*.tosspayments.com https://*.toss.im; \
    font-src 'self' https://*.toss.im https://*.tosspayments.com; \
    img-src 'self' data: https://*.tosspayments.com https://*.toss.im; \
    connect-src 'self' https://*.tosspayments.com https://*.toss.im; \
    frame-src https://*.tosspayments.com https://toss.im https://*.toss.im; \
    base-uri 'none'; form-action 'self' https://*.tosspayments.com https://toss.im https://*.toss.im; frame-ancestors 'none'";

#[derive(Clone)]
pub struct PayState {
    pub pool: PgPool,
    pub gateway: Arc<dyn PaymentGateway>,
    pub verified_price_won: i64,
    pub service_hours: Option<ServiceHours>,
    pub rate_limiter: Option<Arc<RateLimiter>>,
}

pub fn routes(state: PayState) -> Router {
    Router::new()
        .route("/r/{token}/checkout", get(checkout_page))
        .route("/r/{token}/checkout/success", get(checkout_success))
        .route("/r/{token}/checkout/fail", get(checkout_fail))
        .route(
            "/api/pay/confirm",
            post(confirm).layer(DefaultBodyLimit::max(CONFIRM_BODY_LIMIT)),
        )
        .route(
            "/api/pay/webhook",
            post(webhook).layer(DefaultBodyLimit::max(WEBHOOK_BODY_LIMIT)),
        )
        .with_state(state)
}

#[derive(Template)]
#[template(path = "checkout.html")]
struct CheckoutPage {
    token: String,
    room_id: String,
    payment_key: String,
    amount_won: i64,
    amount_display: String,
    is_fake: bool,
    is_test_key: bool,
    widget_client_key: Option<String>,
    error_message: Option<String>,
    service_hours_closed: bool,
    service_hours_label: String,
    service_hours_open_time: String,
}

#[derive(Template)]
#[template(path = "expired.html")]
struct ExpiredPage;

#[derive(Template)]
#[template(path = "missing.html")]
struct MissingPage;

fn render(page: impl Template, status: StatusCode) -> Response {
    match page.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => {
            tracing::error!(error = %err, "payment template failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

fn api_error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

pub fn format_won(amount_won: i64) -> String {
    let digits = amount_won.unsigned_abs().to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if amount_won < 0 { "-" } else { "" };
    format!("{sign}{grouped}원")
}

#[derive(sqlx::FromRow)]
struct CheckoutSeatRow {
    room_id: Uuid,
    partner: String,
    status: String,
    base_level: String,
    created_at: OffsetDateTime,
    paid_at: Option<OffsetDateTime>,
}

async fn load_checkout_seat(
    pool: &PgPool,
    raw_token: &str,
) -> Result<Option<(ParticipantToken, CheckoutSeatRow)>, sqlx::Error> {
    let Some(token) = ParticipantToken::parse(raw_token) else {
        return Ok(None);
    };
    let row: Option<CheckoutSeatRow> = sqlx::query_as(
        "SELECT p.room_id, p.partner, r.status, r.base_level, r.created_at, r.paid_at
         FROM participants p
         JOIN rooms r ON r.id = p.room_id
         WHERE p.token_hash = $1",
    )
    .bind(token.hash().as_bytes())
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (token, r)))
}

async fn checkout_page(State(pay): State<PayState>, Path(raw_token): Path<String>) -> Response {
    let found = match load_checkout_seat(&pay.pool, &raw_token).await {
        Ok(found) => found,
        Err(err) => {
            tracing::error!(error = %err, "checkout seat lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let Some((token, row)) = found else {
        return render(MissingPage, StatusCode::NOT_FOUND);
    };
    if row.partner != Partner::A.as_str() {
        return render(MissingPage, StatusCode::NOT_FOUND);
    }
    let tok_hex = token.to_hex();
    if row.base_level != BaseLevel::Verified.as_str() {
        return Redirect::to(&format!("/r/{tok_hex}")).into_response();
    }
    let Ok(mut status) = row.status.parse::<RoomStatus>() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut row = row;
    let now = OffsetDateTime::now_utc();
    for _ in 0..2 {
        let ttl_anchor = row.paid_at.unwrap_or(row.created_at);
        if status == RoomStatus::Expired {
            return render(ExpiredPage, StatusCode::OK);
        }
        if is_expirable(status) && is_overdue(ttl_anchor, now) {
            if let Ok(mut tx) = pay.pool.begin().await
                && expire_room_in(&mut tx, RoomId(row.room_id), now)
                    .await
                    .unwrap_or(false)
            {
                let _ = tx.commit().await;
                return render(ExpiredPage, StatusCode::OK);
            }
            if let Ok(Some((_, fresh))) = load_checkout_seat(&pay.pool, &raw_token).await
                && let Ok(fresh_status) = fresh.status.parse::<RoomStatus>()
            {
                row = fresh;
                status = fresh_status;
                continue;
            }
            return render(ExpiredPage, StatusCode::OK);
        }
        break;
    }
    match status {
        RoomStatus::PendingPayment => render_checkout_form(&pay, &tok_hex, row.room_id, None),
        RoomStatus::Created | RoomStatus::Held | RoomStatus::Opened => {
            Redirect::to(&format!("/r/{tok_hex}")).into_response()
        }
        RoomStatus::WaitingForPartner => {
            Redirect::to(&format!("/r/{tok_hex}/invite")).into_response()
        }
        RoomStatus::Expired => render(ExpiredPage, StatusCode::OK),
    }
}

fn render_checkout_form(
    pay: &PayState,
    token: &str,
    room_id: Uuid,
    error_message: Option<String>,
) -> Response {
    let status = if error_message.is_some() {
        StatusCode::CONFLICT
    } else {
        StatusCode::OK
    };
    let effective_hours = pay.service_hours.unwrap_or(ServiceHours::DEFAULT_CLEAN_KST);
    let service_hours_closed = pay.service_hours.is_some_and(|h| !h.is_open_now());
    let widget_client_key = if service_hours_closed {
        None
    } else {
        pay.gateway.widget().map(|w| w.client_key.clone())
    };
    let is_fake = !service_hours_closed && widget_client_key.is_none();
    let is_test_key = widget_client_key
        .as_deref()
        .is_some_and(|k| k.starts_with("test_"));
    let mut response = render(
        CheckoutPage {
            token: token.to_owned(),
            room_id: room_id.to_string(),
            payment_key: format!("fake-{}", Uuid::new_v4()),
            amount_won: pay.verified_price_won,
            amount_display: format_won(pay.verified_price_won),
            is_fake,
            is_test_key,
            widget_client_key,
            error_message,
            service_hours_closed,
            service_hours_label: effective_hours.label(),
            service_hours_open_time: effective_hours.open_time_label(),
        },
        status,
    );
    if !is_fake && !service_hours_closed {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(TOSS_CHECKOUT_CSP),
        );
    }
    response
}

#[derive(Deserialize)]
struct TossSuccessQuery {
    #[serde(rename = "paymentKey")]
    payment_key: String,
    #[serde(rename = "orderId")]
    order_id: String,
    amount: i64,
}

async fn checkout_success(
    State(pay): State<PayState>,
    Path(raw_token): Path<String>,
    query: Result<Query<TossSuccessQuery>, QueryRejection>,
) -> Response {
    let found = match load_checkout_seat(&pay.pool, &raw_token).await {
        Ok(found) => found,
        Err(err) => {
            tracing::error!(error = %err, "checkout success seat lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let Some((token, row)) = found else {
        return render(MissingPage, StatusCode::NOT_FOUND);
    };
    if row.partner != Partner::A.as_str() {
        return render(MissingPage, StatusCode::NOT_FOUND);
    }
    let tok_hex = token.to_hex();
    if row.base_level != BaseLevel::Verified.as_str() {
        return Redirect::to(&format!("/r/{tok_hex}")).into_response();
    }
    let Ok(Query(params)) = query else {
        return render_checkout_form(
            &pay,
            &tok_hex,
            row.room_id,
            Some("결제 결과를 확인하지 못했어요. 다시 시도해 주세요.".into()),
        );
    };
    let Ok(order_uuid) = Uuid::parse_str(params.order_id.trim()) else {
        return render_checkout_form(
            &pay,
            &tok_hex,
            row.room_id,
            Some("주문 정보가 맞지 않아요. 다시 시도해 주세요.".into()),
        );
    };
    if order_uuid != row.room_id {
        return render_checkout_form(
            &pay,
            &tok_hex,
            row.room_id,
            Some("주문 정보가 맞지 않아요. 다시 시도해 주세요.".into()),
        );
    }
    let result = confirm_payment(
        &pay.pool,
        pay.gateway.as_ref(),
        pay.verified_price_won,
        ConfirmInput {
            room_id: RoomId(row.room_id),
            payment_key: params.payment_key,
            amount_won: params.amount,
        },
    )
    .await;
    confirm_form_response(&pay, row.room_id, Some(&tok_hex), result).await
}

async fn checkout_fail(State(pay): State<PayState>, Path(raw_token): Path<String>) -> Response {
    let found = match load_checkout_seat(&pay.pool, &raw_token).await {
        Ok(found) => found,
        Err(err) => {
            tracing::error!(error = %err, "checkout fail seat lookup failed");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let Some((token, row)) = found else {
        return render(MissingPage, StatusCode::NOT_FOUND);
    };
    if row.partner != Partner::A.as_str() {
        return render(MissingPage, StatusCode::NOT_FOUND);
    }
    let tok_hex = token.to_hex();
    if row.status != RoomStatus::PendingPayment.as_str() {
        return Redirect::to(&format!("/r/{tok_hex}")).into_response();
    }
    render_checkout_form(
        &pay,
        &tok_hex,
        row.room_id,
        Some("결제가 취소되었거나 완료되지 않았어요. 다시 시도해 주세요.".into()),
    )
}

#[derive(Deserialize)]
struct ConfirmJsonBody {
    #[serde(alias = "orderId")]
    room_id: String,
    #[serde(alias = "paymentKey")]
    payment_key: String,
    #[serde(alias = "amount")]
    amount_won: i64,
    token: Option<String>,
}

struct ConfirmBody {
    room_id: Uuid,
    payment_key: String,
    amount_won: i64,
    token: Option<String>,
}

fn parse_confirm_json(body: &[u8]) -> Result<ConfirmBody, ()> {
    let raw: ConfirmJsonBody = serde_json::from_slice(body).map_err(|_| ())?;
    let room_id = Uuid::parse_str(raw.room_id.trim()).map_err(|_| ())?;
    Ok(ConfirmBody {
        room_id,
        payment_key: raw.payment_key,
        amount_won: raw.amount_won,
        token: raw.token,
    })
}

fn is_form_request(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.split(';').next().is_some_and(|mime| {
                mime.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        })
}

async fn confirm(State(pay): State<PayState>, headers: HeaderMap, body: Bytes) -> Response {
    let is_form = is_form_request(&headers);
    let parsed: Result<ConfirmBody, ()> = if is_form {
        parse_confirm_form(&body)
    } else {
        parse_confirm_json(&body)
    };
    let Ok(req) = parsed else {
        return api_error(StatusCode::BAD_REQUEST, "invalid_input");
    };

    let result = confirm_payment(
        &pay.pool,
        pay.gateway.as_ref(),
        pay.verified_price_won,
        ConfirmInput {
            room_id: RoomId(req.room_id),
            payment_key: req.payment_key,
            amount_won: req.amount_won,
        },
    )
    .await;

    if is_form {
        return confirm_form_response(&pay, req.room_id, req.token.as_deref(), result).await;
    }

    match result {
        Ok(Confirmed::Paid { payment_id }) => Json(json!({
            "status": "CONFIRMED",
            "payment_id": payment_id.0.to_string(),
        }))
        .into_response(),
        Ok(Confirmed::AlreadyPaid { payment_id }) => Json(json!({
            "status": "CONFIRMED",
            "payment_id": payment_id.0.to_string(),
            "already_paid": true,
        }))
        .into_response(),
        Err(ConfirmError::DuplicateRefunded { payment_id, status }) => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "already_paid_refunded",
                "payment_id": payment_id.0.to_string(),
                "status": status.as_str(),
            })),
        )
            .into_response(),
        Err(ConfirmError::ExpiredRefunded { payment_id, status }) => (
            StatusCode::GONE,
            Json(json!({
                "error": "expired_refunded",
                "payment_id": payment_id.0.to_string(),
                "status": status.as_str(),
            })),
        )
            .into_response(),
        Err(ConfirmError::AmountMismatch { .. }) => {
            api_error(StatusCode::BAD_REQUEST, "amount_mismatch")
        }
        Err(ConfirmError::InvalidPaymentKey) => {
            api_error(StatusCode::BAD_REQUEST, "invalid_payment_key")
        }
        Err(ConfirmError::PaymentKeyMismatch) => {
            api_error(StatusCode::CONFLICT, "payment_key_mismatch")
        }
        Err(ConfirmError::RoomNotFound) => api_error(StatusCode::NOT_FOUND, "not_found"),
        Err(ConfirmError::NotPayable) => api_error(StatusCode::CONFLICT, "not_payable"),
        Err(ConfirmError::Gateway(_)) => api_error(StatusCode::BAD_GATEWAY, "gateway_error"),
        Err(err) => {
            tracing::error!(error = %err, "payment confirm failed");
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

async fn confirm_form_response(
    pay: &PayState,
    room_id: Uuid,
    raw_token: Option<&str>,
    result: Result<Confirmed, ConfirmError>,
) -> Response {
    let valid_token = match raw_token {
        Some(raw) => match load_checkout_seat(&pay.pool, raw).await {
            Ok(Some((tok, row)))
                if row.room_id == room_id && row.partner == Partner::A.as_str() =>
            {
                Some(tok.to_hex())
            }
            _ => None,
        },
        None => None,
    };

    match result {
        Ok(Confirmed::Paid { .. } | Confirmed::AlreadyPaid { .. }) => match valid_token {
            Some(tok) => Redirect::to(&format!("/r/{tok}")).into_response(),
            None => Json(json!({ "status": "CONFIRMED" })).into_response(),
        },
        Err(ConfirmError::ExpiredRefunded { .. }) => render(ExpiredPage, StatusCode::GONE),
        Err(ConfirmError::DuplicateRefunded { .. }) => match valid_token {
            Some(tok) => Redirect::to(&format!("/r/{tok}")).into_response(),
            None => api_error(StatusCode::CONFLICT, "already_paid_refunded"),
        },
        Err(ConfirmError::AmountMismatch { .. }) => match valid_token {
            Some(tok) => render_checkout_form(
                pay,
                &tok,
                room_id,
                Some("결제 금액이 맞지 않아 취소했어요. 다시 시도해 주세요.".into()),
            ),
            None => api_error(StatusCode::BAD_REQUEST, "amount_mismatch"),
        },
        Err(ConfirmError::Gateway(_)) => match valid_token {
            Some(tok) => render_checkout_form(
                pay,
                &tok,
                room_id,
                Some("결제 처리 중 문제가 생겼어요. 잠시 후 다시 시도해 주세요.".into()),
            ),
            None => api_error(StatusCode::BAD_GATEWAY, "gateway_error"),
        },
        Err(err) => {
            tracing::error!(error = %err, "checkout form confirm failed");
            match valid_token {
                Some(tok) => render_checkout_form(
                    pay,
                    &tok,
                    room_id,
                    Some("결제를 확인하지 못했어요. 다시 시도해 주세요.".into()),
                ),
                None => api_error(StatusCode::BAD_REQUEST, "invalid_input"),
            }
        }
    }
}

async fn webhook(
    State(pay): State<PayState>,
    addr: ClientAddr,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(limiter) = pay.rate_limiter.as_ref()
        && let Err(hit) = limiter.check_webhook(addr.bucket_ip())
    {
        return api_limit_response("/api/pay/webhook", hit);
    }
    let signature = headers
        .get(WEBHOOK_SIGNATURE_HEADER)
        .and_then(|v| v.to_str().ok());
    match process_webhook(
        &pay.pool,
        pay.gateway.as_ref(),
        pay.verified_price_won,
        signature,
        &body,
    )
    .await
    {
        Ok(WebhookOutcome::Processed) => Json(json!({ "status": "ok" })).into_response(),
        Ok(WebhookOutcome::Duplicate) => Json(json!({ "status": "duplicate" })).into_response(),
        Ok(WebhookOutcome::Ignored) => Json(json!({ "status": "ignored" })).into_response(),
        Err(WebhookError::Unauthorized(_)) => {
            api_error(StatusCode::UNAUTHORIZED, "invalid_signature")
        }
        Err(WebhookError::InvalidPayload) => api_error(StatusCode::BAD_REQUEST, "invalid_payload"),
        Err(WebhookError::Gateway(_)) => api_error(StatusCode::BAD_GATEWAY, "gateway_error"),
        Err(err) => {
            tracing::error!(error = %err, "payment webhook failed");
            api_error(StatusCode::INTERNAL_SERVER_ERROR, "internal")
        }
    }
}

fn parse_confirm_form(body: &[u8]) -> Result<ConfirmBody, ()> {
    let text = std::str::from_utf8(body).map_err(|_| ())?;
    let mut room_id: Option<Uuid> = None;
    let mut payment_key: Option<String> = None;
    let mut amount_won: Option<i64> = None;
    let mut token: Option<String> = None;

    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(k)?;
        let val = percent_decode(v)?;
        match key.as_str() {
            "room_id" | "orderId" => room_id = Some(val.parse().map_err(|_| ())?),
            "payment_key" | "paymentKey" => payment_key = Some(val),
            "amount_won" | "amount" => amount_won = Some(val.parse().map_err(|_| ())?),
            "token" if !val.is_empty() => token = Some(val),
            _ => {}
        }
    }

    Ok(ConfirmBody {
        room_id: room_id.ok_or(())?,
        payment_key: payment_key.ok_or(())?,
        amount_won: amount_won.ok_or(())?,
        token,
    })
}

fn percent_decode(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'%' => return Err(()),
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn hex_val(b: u8) -> Result<u8, ()> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_won_with_thousands_separators() {
        assert_eq!(format_won(9_900), "9,900원");
        assert_eq!(format_won(19_900), "19,900원");
        assert_eq!(format_won(1_000_000), "1,000,000원");
        assert_eq!(format_won(500), "500원");
    }

    #[test]
    fn parses_form_confirm_payload() {
        let id = Uuid::new_v4();
        let body = format!("room_id={id}&payment_key=fake%2D123&amount_won=9900&token=abc");
        let parsed = parse_confirm_form(body.as_bytes()).unwrap();
        assert_eq!(parsed.room_id, id);
        assert_eq!(parsed.payment_key, "fake-123");
        assert_eq!(parsed.amount_won, 9_900);
        assert_eq!(parsed.token.as_deref(), Some("abc"));
    }
}
