use http_body_util::Full;
use hyper::body::Bytes;
use hyper::{Method, Response, StatusCode, header};

use enclave::{FakeProvider, Handle};

pub fn handle(
    provider: &FakeProvider,
    method: &Method,
    action: &str,
    handle_str: &str,
    body: &[u8],
) -> Response<Full<Bytes>> {
    let Some(handle) = Handle::parse(handle_str) else {
        return json_error(StatusCode::NOT_FOUND, "not_found");
    };
    match (method, action) {
        (&Method::GET, "approve") => {
            let html = format!(
                "<!doctype html><html lang=\"ko\"><head><meta charset=\"utf-8\">\
                 <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
                 <title>가짜 간편인증 승인</title></head><body>\
                 <h1>간편인증 테스트 승인</h1>\
                 <form method=\"post\" action=\"/dev/approve/{handle_str}\">\
                 <input type=\"hidden\" name=\"decision\" value=\"approve\">\
                 <button type=\"submit\">승인</button></form>\
                 <form method=\"post\" action=\"/dev/cancel/{handle_str}\">\
                 <input type=\"hidden\" name=\"decision\" value=\"cancel\">\
                 <button type=\"submit\">취소</button></form>\
                 </body></html>"
            );
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                .header(header::CACHE_CONTROL, "no-store")
                .header(
                    header::CONTENT_SECURITY_POLICY,
                    "default-src 'self'; form-action 'self'; frame-ancestors 'none'",
                )
                .body(Full::new(Bytes::from(html)))
                .expect("valid response")
        }
        (&Method::POST, "approve") => {
            let cancel = body == b"decision=cancel"
                || std::str::from_utf8(body).is_ok_and(|s| s.contains("decision=cancel"));
            let ok = if cancel {
                provider.cancel(&handle)
            } else {
                provider.approve(&handle)
            };
            if ok {
                json_ok(r#"{"ok":true}"#)
            } else {
                json_error(StatusCode::CONFLICT, "already_answered")
            }
        }
        (&Method::POST, "cancel") => {
            if provider.cancel(&handle) {
                json_ok(r#"{"ok":true}"#)
            } else {
                json_error(StatusCode::CONFLICT, "already_answered")
            }
        }
        _ => json_error(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed"),
    }
}

fn json_ok(body: &'static str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("valid response")
}

fn json_error(status: StatusCode, code: &'static str) -> Response<Full<Bytes>> {
    let body = format!(r#"{{"error":"{code}"}}"#);
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from(body)))
        .expect("valid response")
}
