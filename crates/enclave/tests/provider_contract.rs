//! The tests every provider passes, written against the `Provider` trait. Both `FakeProvider` and
//! `CodefProvider` (over recorded CODEF sandbox samples) run through the same `contract`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use enclave::{
    Answers, AuthMethod, BirthDate, Carrier, CivilDate, CodefConfig, CodefCredentials, CodefEnv,
    CodefProvider, FakeProvider, Handle, Identity, Provider, ProviderError, Secret, TaxYears,
    to_verified_input,
};
use engine::{AllowanceToParents, NetAssets, OtherTransfers, RentByTransfer};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// What the contract needs from a provider beyond the trait: people it knows, and the phone.
trait Harness {
    type P: Provider;
    fn provider(&self) -> &Self::P;
    /// A person the provider has records for, with three complete years and no arrears.
    fn known(&self) -> Identity;
    /// A person the provider has no records for.
    fn unknown(&self) -> Identity;
    fn approve(&self, handle: &Handle);
    fn cancel(&self, handle: &Handle);
    /// A provider like `provider()` that gives up waiting after `timeout`.
    fn with_timeout(&self, timeout: Duration) -> Self::P;
}

struct Fake(FakeProvider);

fn person(name: &str) -> Identity {
    Identity {
        name: name.to_owned(),
        birth_date: BirthDate {
            year: 1994,
            month: 3,
            day: 9,
        },
        phone: "01000000000".into(),
        rrn_back: String::new(),
        include_wetax: false,
        carrier: Carrier::LgUplus,
    }
}

impl Harness for Fake {
    type P = FakeProvider;
    fn provider(&self) -> &FakeProvider {
        &self.0
    }
    fn known(&self) -> Identity {
        person("테스트 steady")
    }
    fn unknown(&self) -> Identity {
        person("테스트 nobody")
    }
    fn approve(&self, handle: &Handle) {
        assert!(self.0.approve(handle));
    }
    fn cancel(&self, handle: &Handle) {
        assert!(self.0.cancel(handle));
    }
    fn with_timeout(&self, timeout: Duration) -> FakeProvider {
        FakeProvider::new().with_timeout(timeout)
    }
}

fn years() -> TaxYears {
    TaxYears::last_three(CivilDate::new(2026, 12, 12).unwrap())
}

async fn contract<H: Harness>(h: &H) {
    let provider = h.provider();

    // An approved fetch returns one entry per requested year, in order, and nothing else.
    let known = Secret::new(h.known());
    let pending = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    h.approve(pending.handle());
    let scrape = provider.fetch(pending, years()).await.unwrap();
    let got: Vec<u16> = scrape.years.iter().map(|y| y.year).collect();
    assert_eq!(got, years().years());
    assert!(
        scrape
            .years
            .iter()
            .all(|y| y.income.is_some() && y.card_and_cash.is_some() && y.health_paid.is_some())
    );
    assert_eq!(scrape.arrears.national_tax, Some(false));
    assert_eq!(format!("{scrape:?}"), "Scrape(..)");
    assert_eq!(format!("{known:?}"), "Secret(..)");

    // Two requests get two handles.
    let a = provider.start(&known, AuthMethod::Pass).await.unwrap();
    let b = provider.start(&known, AuthMethod::Pass).await.unwrap();
    assert_ne!(a.handle(), b.handle());
    h.cancel(a.handle());
    h.cancel(b.handle());
    assert_eq!(
        provider.fetch(a, years()).await.unwrap_err(),
        ProviderError::Cancelled
    );
    assert_eq!(
        provider.fetch(b, years()).await.unwrap_err(),
        ProviderError::Cancelled
    );

    // An unknown person is NotFound, and the error names nothing about them.
    let unknown = Secret::new(h.unknown());
    let err = provider
        .start(&unknown, AuthMethod::Kakao)
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::NotFound);
    assert_eq!(err.to_string(), "not_found");

    // No approval within the timeout is TimedOut.
    let slow = h.with_timeout(Duration::from_millis(100));
    let pending = slow.start(&known, AuthMethod::Kakao).await.unwrap();
    assert_eq!(
        slow.fetch(pending, years()).await.unwrap_err(),
        ProviderError::TimedOut
    );
}

// ---------------------------------------------------------------------------
// Recorded CODEF sandbox mock server and contract harness
// ---------------------------------------------------------------------------

const FIX_PROOF_INCOME: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/proof-income.json");
const FIX_PROOF_INCOME_TWO_YEAR: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/proof-income-two-year.json");
const FIX_CREDIT_2023: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/income-tax-credit-2023.json");
const FIX_CREDIT_2024: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/income-tax-credit-2024.json");
const FIX_CREDIT_2025: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/income-tax-credit-2025.json");
const FIX_NHIS: &str = include_str!("../../../fixtures/provider/codef-sandbox/nhis-payment.json");
const FIX_NATIONAL_TAX: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/national-tax.json");
const FIX_LOCAL_TAX: &str = include_str!("../../../fixtures/provider/codef-sandbox/local-tax.json");
const FIX_TWO_WAY_CANCEL: &str =
    include_str!("../../../fixtures/provider/codef-sandbox/two-way-cancel.json");

#[derive(Clone, Copy, PartialEq, Eq)]
enum PhoneState {
    Pending,
    Approved,
    Cancelled,
}

#[derive(Default)]
struct MockCodefState {
    next_jti: AtomicU64,
    oauth_calls: AtomicU64,
    saw_basic_auth: AtomicBool,
    saw_encrypted_identity: AtomicBool,
    use_two_year: AtomicBool,
    truncate_nhis: AtomicBool,
    fail_local_tax: AtomicBool,
    fail_national_tax_cf12041: AtomicBool,
    fail_proof_income_cf12100_not_signed: AtomicBool,
    fail_proof_income_cf12100_hours: AtomicBool,
    percent_encode_responses: AtomicBool,
    // Maps jti -> PhoneState, plus FIFO queue of active jtis for approve/cancel from Harness.
    phones: Mutex<HashMap<String, PhoneState>>,
    handle_to_jti: Mutex<HashMap<String, String>>,
    last_jti: Mutex<Option<String>>,
}

fn test_spki_b64() -> String {
    let mut n = vec![0x00u8; 128];
    n[0] = 0xc5;
    n[127] = 0x0b;
    let mut int_n = vec![0x02, 0x81, 0x81, 0x00];
    int_n.extend_from_slice(&n);
    let int_e = [0x02, 0x03, 0x01, 0x00, 0x01];
    let mut rsa_seq = Vec::new();
    rsa_seq.extend_from_slice(&int_n);
    rsa_seq.extend_from_slice(&int_e);
    let mut rsa_tlv = vec![0x30, 0x81, rsa_seq.len() as u8];
    rsa_tlv.extend_from_slice(&rsa_seq);
    let mut bit_str = vec![0x03, 0x81, (rsa_tlv.len() + 1) as u8, 0x00];
    bit_str.extend_from_slice(&rsa_tlv);
    let alg_id: [u8; 15] = [
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let mut spki_body = Vec::new();
    spki_body.extend_from_slice(&alg_id);
    spki_body.extend_from_slice(&bit_str);
    let mut spki = vec![0x30, 0x81, spki_body.len() as u8];
    spki.extend_from_slice(&spki_body);
    BASE64.encode(&spki)
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

async fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let header_end = loop {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = std::str::from_utf8(&buf[..header_end]).ok()?.to_owned();
    let first_line = head.lines().next()?;
    let path = first_line.split_whitespace().nth(1)?.to_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Some((path, head, buf[header_end..].to_vec()))
}

async fn write_http_response(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = if status == 200 { "OK" } else { "ERROR" };
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
}

async fn spawn_mock_codef(state: Arc<MockCodefState>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let Some((path, head, body)) = read_http_request(&mut stream).await else {
                    return;
                };
                if path == "/oauth/token" {
                    state.oauth_calls.fetch_add(1, Ordering::Relaxed);
                    if head
                        .lines()
                        .any(|l| l.to_ascii_lowercase().starts_with("authorization: basic "))
                    {
                        state.saw_basic_auth.store(true, Ordering::Relaxed);
                    }
                    let tok = json!({
                        "access_token": "mock-codef-bearer",
                        "token_type": "bearer",
                        "expires_in": 604800,
                        "scope": "read"
                    })
                    .to_string();
                    write_http_response(&mut stream, 200, &tok).await;
                    return;
                }

                let req: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let enc = |raw: &str| {
                    if state.percent_encode_responses.load(Ordering::Relaxed) {
                        percent_encode(raw)
                    } else {
                        raw.to_owned()
                    }
                };

                match path.as_str() {
                    "/v1/kr/public/nt/proof-issue/proof-income" => {
                        if req.get("identityEnc").and_then(Value::as_str).is_some() {
                            state.saw_encrypted_identity.store(true, Ordering::Relaxed);
                        }
                        if req.get("userName").and_then(Value::as_str) == Some("없는사람") {
                            let nf = json!({
                                "result": { "code": "CF-04004", "message": "not found" },
                                "data": {}
                            })
                            .to_string();
                            write_http_response(&mut stream, 200, &enc(&nf)).await;
                            return;
                        }
                        if req.get("is2Way").and_then(Value::as_bool) == Some(true) {
                            let jti = req["twoWayInfo"]["jti"].as_str().unwrap_or("").to_owned();
                            let phone = state
                                .phones
                                .lock()
                                .unwrap()
                                .get(&jti)
                                .copied()
                                .unwrap_or(PhoneState::Pending);
                            match phone {
                                PhoneState::Pending => {
                                    if state
                                        .fail_proof_income_cf12100_hours
                                        .load(Ordering::Relaxed)
                                    {
                                        let closed = json!({
                                            "result": {
                                                "code": "CF-12100",
                                                "message": "해당 기관 오류 메시지가 있습니다",
                                                "extraMessage": "소득금액증명 서비스 이용시간(08:00~22:00)이 아닙니다."
                                            },
                                            "data": {}
                                        })
                                        .to_string();
                                        write_http_response(&mut stream, 200, &enc(&closed)).await;
                                    } else if state
                                        .fail_proof_income_cf12100_not_signed
                                        .swap(false, Ordering::Relaxed)
                                    {
                                        let premature = json!({
                                            "result": {
                                                "code": "CF-12100",
                                                "message": "해당 기관 오류 메시지가 있습니다",
                                                "extraMessage": "인증을 완료한 후 다시 시도해 주세요."
                                            },
                                            "data": {}
                                        })
                                        .to_string();
                                        write_http_response(&mut stream, 200, &enc(&premature))
                                            .await;
                                    } else {
                                        let prompt = json!({
                                            "result": { "code": "CF-03002", "message": "waiting" },
                                            "data": {
                                                "continue2Way": true,
                                                "method": "simpleAuth",
                                                "jobIndex": 0,
                                                "threadIndex": 0,
                                                "jti": jti,
                                                "twoWayTimestamp": 1797400000000i64
                                            }
                                        })
                                        .to_string();
                                        write_http_response(&mut stream, 200, &enc(&prompt)).await;
                                    }
                                }
                                PhoneState::Cancelled => {
                                    write_http_response(&mut stream, 200, &enc(FIX_TWO_WAY_CANCEL))
                                        .await;
                                }
                                PhoneState::Approved => {
                                    let fix = if state.use_two_year.load(Ordering::Relaxed) {
                                        FIX_PROOF_INCOME_TWO_YEAR
                                    } else {
                                        FIX_PROOF_INCOME
                                    };
                                    write_http_response(&mut stream, 200, &enc(fix)).await;
                                }
                            }
                        } else {
                            let n = state.next_jti.fetch_add(1, Ordering::Relaxed) + 1;
                            let jti = format!("sandbox-jti-{n:04}");
                            state
                                .phones
                                .lock()
                                .unwrap()
                                .insert(jti.clone(), PhoneState::Pending);
                            *state.last_jti.lock().unwrap() = Some(jti.clone());
                            let prompt = json!({
                                "result": { "code": "CF-03002", "message": "2way" },
                                "data": {
                                    "continue2Way": true,
                                    "method": "simpleAuth",
                                    "jobIndex": 0,
                                    "threadIndex": 0,
                                    "jti": jti,
                                    "twoWayTimestamp": 1797400000000i64
                                }
                            })
                            .to_string();
                            write_http_response(&mut stream, 200, &enc(&prompt)).await;
                        }
                    }
                    "/v1/kr/public/nt/etc-yearend-tax/income-tax-credit" => {
                        let fix = match req.get("searchStartYear").and_then(Value::as_str) {
                            Some("2023") => FIX_CREDIT_2023,
                            Some("2024") => FIX_CREDIT_2024,
                            _ => FIX_CREDIT_2025,
                        };
                        write_http_response(&mut stream, 200, &enc(fix)).await;
                    }
                    "/v1/kr/public/pp/nhis-insurance-payment/confirmation" => {
                        if state.truncate_nhis.load(Ordering::Relaxed) {
                            let truncated = &FIX_NHIS[..64];
                            write_http_response(&mut stream, 200, truncated).await;
                        } else {
                            write_http_response(&mut stream, 200, &enc(FIX_NHIS)).await;
                        }
                    }
                    "/v1/kr/public/nt/proof-issue/tax-cert-all" => {
                        if state.fail_national_tax_cf12041.load(Ordering::Relaxed) {
                            let night_closed = json!({
                                "result": { "code": "CF-12041", "message": "서비스 이용시간이 아닙니다" },
                                "data": {}
                            })
                            .to_string();
                            write_http_response(&mut stream, 200, &enc(&night_closed)).await;
                        } else {
                            write_http_response(&mut stream, 200, &enc(FIX_NATIONAL_TAX)).await;
                        }
                    }
                    "/v1/kr/public/mw/localtax-payment-certificate/inquiry" => {
                        if state.fail_local_tax.load(Ordering::Relaxed) {
                            write_http_response(&mut stream, 503, r#"{"error":"down"}"#).await;
                        } else {
                            write_http_response(&mut stream, 200, &enc(FIX_LOCAL_TAX)).await;
                        }
                    }
                    _ => write_http_response(&mut stream, 404, "{}").await,
                }
            });
        }
    });
    format!("http://{addr}")
}

struct CodefHarness {
    provider: CodefProvider,
    base_url: String,
    state: Arc<MockCodefState>,
}

impl CodefHarness {
    async fn new(percent_encode: bool) -> Self {
        let state = Arc::new(MockCodefState::default());
        state
            .percent_encode_responses
            .store(percent_encode, Ordering::Relaxed);
        let base_url = spawn_mock_codef(Arc::clone(&state)).await;
        let provider = Self::make_provider(&base_url, Duration::from_secs(5));
        Self {
            provider,
            base_url,
            state,
        }
    }

    fn make_provider(base_url: &str, timeout: Duration) -> CodefProvider {
        let cfg = CodefConfig::new(
            CodefEnv::Sandbox,
            CodefCredentials {
                client_id: "sandbox-cid".into(),
                client_secret: "sandbox-csec".into(),
                public_key: test_spki_b64(),
            },
            Some(base_url.to_owned()),
            Some(base_url.to_owned()),
            false,
        )
        .unwrap()
        .with_timeout(timeout)
        .with_poll_interval(Duration::from_millis(10))
        .with_allow_masked_sandbox(false);
        CodefProvider::new(cfg).unwrap()
    }

    fn set_phone(&self, handle: &Handle, decision: PhoneState) {
        let mut map = self.state.handle_to_jti.lock().unwrap();
        let jti = map.entry(handle.to_string()).or_insert_with(|| {
            // Pair unassigned handles with the oldest still-pending jti.
            let phones = self.state.phones.lock().unwrap();
            let mut keys: Vec<String> = phones
                .iter()
                .filter(|(_, s)| **s == PhoneState::Pending)
                .map(|(k, _)| k.clone())
                .collect();
            keys.sort();
            keys.into_iter()
                .next()
                .or_else(|| self.state.last_jti.lock().unwrap().clone())
                .expect("pending jti")
        });
        self.state
            .phones
            .lock()
            .unwrap()
            .insert(jti.clone(), decision);
    }
}

impl Harness for CodefHarness {
    type P = CodefProvider;
    fn provider(&self) -> &CodefProvider {
        &self.provider
    }
    fn known(&self) -> Identity {
        person("샌드박스샘플")
    }
    fn unknown(&self) -> Identity {
        person("없는사람")
    }
    fn approve(&self, handle: &Handle) {
        self.set_phone(handle, PhoneState::Approved);
    }
    fn cancel(&self, handle: &Handle) {
        self.set_phone(handle, PhoneState::Cancelled);
    }
    fn with_timeout(&self, timeout: Duration) -> CodefProvider {
        Self::make_provider(&self.base_url, timeout)
    }
}

#[tokio::test]
async fn fake_provider_meets_the_contract() {
    contract(&Fake(FakeProvider::new())).await;
}

#[tokio::test]
async fn codef_provider_meets_the_contract() {
    let h = CodefHarness::new(true).await;
    contract(&h).await;
    assert!(h.state.saw_basic_auth.load(Ordering::Relaxed));
    assert!(h.state.saw_encrypted_identity.load(Ordering::Relaxed));
    // 1 cached OAuth call for `h.provider()` + 1 for `h.with_timeout(..)`.
    assert_eq!(h.state.oauth_calls.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn codef_provider_enforces_call_count_two_year_truncation_and_same_level() {
    let h = CodefHarness::new(false).await;
    let known = Secret::new(h.known());

    // 1. Happy path call count: 1 two-way prompt + 1 two-way continue + 3 credit + 1 nhis + 1 nat + 1 loc = 8 calls.
    let pending = h.provider.start(&known, AuthMethod::Kakao).await.unwrap();
    h.approve(pending.handle());
    let scrape = h.provider.fetch(pending, years()).await.unwrap();
    assert_eq!(h.provider.call_count(), 8);
    assert_eq!(scrape.arrears.local_tax, Some(false));
    assert_eq!(scrape.arrears.health_premium, Some(false));

    // 2. Fewer than 3 years served -> years_used == 2.
    h.state.use_two_year.store(true, Ordering::Relaxed);
    let pending = h.provider.start(&known, AuthMethod::Toss).await.unwrap();
    h.approve(pending.handle());
    let scrape = h.provider.fetch(pending, years()).await.unwrap();
    let verified = to_verified_input(
        scrape,
        Answers {
            allowance_to_parents: AllowanceToParents::None,
            rent_by_transfer: RentByTransfer::None,
            other_transfers: OtherTransfers::None,
        },
        NetAssets::new(100_000_000).unwrap(),
    )
    .unwrap();
    assert_eq!(verified.years.as_slice().len(), 2);
    h.state.use_two_year.store(false, Ordering::Relaxed);

    // 3. Truncated response -> Malformed with field name only and no response text.
    h.state.truncate_nhis.store(true, Ordering::Relaxed);
    let pending = h.provider.start(&known, AuthMethod::Naver).await.unwrap();
    h.approve(pending.handle());
    let err = h.provider.fetch(pending, years()).await.unwrap_err();
    assert_eq!(
        err,
        ProviderError::Malformed {
            field: "nhis_payment"
        }
    );
    assert_eq!(err.to_string(), "malformed: nhis_payment");
    h.state.truncate_nhis.store(false, Ordering::Relaxed);

    // 4. Failing one required Clean Pass product fails the whole fetch (same-level invariant).
    h.state.fail_local_tax.store(true, Ordering::Relaxed);
    let pending = h.provider.start(&known, AuthMethod::Pass).await.unwrap();
    h.approve(pending.handle());
    assert_eq!(
        h.provider.fetch(pending, years()).await.unwrap_err(),
        ProviderError::Unavailable
    );
}

#[tokio::test]
async fn codef_one_shot_hometax_waits_for_explicit_confirm_without_burning_retries() {
    let h = CodefHarness::new(false).await;
    let cfg = CodefConfig::new(
        CodefEnv::Sandbox,
        CodefCredentials {
            client_id: "sandbox-cid".into(),
            client_secret: "sandbox-csec".into(),
            public_key: test_spki_b64(),
        },
        Some(h.base_url.clone()),
        Some(h.base_url.clone()),
        false,
    )
    .unwrap()
    .with_one_shot_hometax(true)
    .with_allow_masked_sandbox(false);
    let provider = Arc::new(CodefProvider::new(cfg).unwrap());

    let known = Secret::new(h.known());
    let pending = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    let handle = pending.handle().clone();
    let handle_str = handle.to_string();

    let p_clone = Arc::clone(&provider);
    let fetch_task = tokio::spawn(async move { p_clone.fetch(pending, years()).await });

    // Wait briefly so `fetch` enters `wait_two_way_slot` on step 1; initial Push 1 must send
    // ONLY 1 clean `proof_income` call with zero premature `is2Way=true` or concurrent calls.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let p0 = provider.step_progress_for(&handle_str).unwrap();
    assert_eq!(p0.step, 1);
    assert!(!p0.checking);
    assert_eq!(p0.retry_count, 0);
    assert_eq!(provider.call_count(), 1);

    // Early click BEFORE signing on phone -> 1 retry recorded (`CF-03002`), still waiting cleanly.
    provider.confirm_for(Some(&handle_str));
    tokio::time::sleep(Duration::from_millis(450)).await;
    let p1 = provider.step_progress_for(&handle_str).unwrap();
    assert_eq!(p1.step, 1);
    assert!(!p1.checking);
    assert_eq!(p1.retry_count, 1);

    // Now the user completes phone signing and taps confirm -> Push 1 completes and advances to Step 2,
    // then a second confirm completes Push 2 (yeartax).
    h.approve(&handle);
    provider.confirm_for(Some(&handle_str));
    let scrape = tokio::time::timeout(Duration::from_secs(5), fetch_task)
        .await
        .expect("completed within timeout")
        .unwrap()
        .unwrap();
    assert_eq!(scrape.years.len(), 3);
    assert_eq!(scrape.arrears.national_tax, Some(false));
}

#[tokio::test]
async fn codef_one_shot_hometax_degrades_gracefully_when_national_tax_returns_cf12041() {
    let h = CodefHarness::new(false).await;
    h.state
        .fail_national_tax_cf12041
        .store(true, Ordering::Relaxed);
    let cfg = CodefConfig::new(
        CodefEnv::Sandbox,
        CodefCredentials {
            client_id: "sandbox-cid".into(),
            client_secret: "sandbox-csec".into(),
            public_key: test_spki_b64(),
        },
        Some(h.base_url.clone()),
        Some(h.base_url.clone()),
        false,
    )
    .unwrap()
    .with_one_shot_hometax(true)
    .with_allow_masked_sandbox(false);
    let provider = Arc::new(CodefProvider::new(cfg).unwrap());

    let known = Secret::new(h.known());
    let pending = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    let handle = pending.handle().clone();
    let handle_str = handle.to_string();

    let p_clone = Arc::clone(&provider);
    let fetch_task = tokio::spawn(async move { p_clone.fetch(pending, years()).await });

    tokio::time::sleep(Duration::from_millis(250)).await;
    h.approve(&handle);
    provider.confirm_for(Some(&handle_str));
    let scrape = tokio::time::timeout(Duration::from_secs(5), fetch_task)
        .await
        .expect("completed within timeout")
        .unwrap()
        .unwrap();
    assert_eq!(scrape.years.len(), 3);
    assert_eq!(scrape.arrears.national_tax, None);
    // 1 initial proof_income + 1 continuation proof_income + 1 national_tax (no extra retry spam) + 3 yeartax = 6 calls
    assert_eq!(provider.call_count(), 6);
}

#[tokio::test]
async fn codef_one_shot_hometax_recovers_premature_cf12100_and_classifies_service_hours() {
    let h = CodefHarness::new(false).await;
    h.state
        .fail_proof_income_cf12100_not_signed
        .store(true, Ordering::Relaxed);
    let cfg = CodefConfig::new(
        CodefEnv::Sandbox,
        CodefCredentials {
            client_id: "sandbox-cid".into(),
            client_secret: "sandbox-csec".into(),
            public_key: test_spki_b64(),
        },
        Some(h.base_url.clone()),
        Some(h.base_url.clone()),
        false,
    )
    .unwrap()
    .with_one_shot_hometax(true)
    .with_allow_masked_sandbox(false);
    let provider = Arc::new(CodefProvider::new(cfg).unwrap());

    let known = Secret::new(h.known());
    let pending = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    let handle_str = pending.handle().to_string();

    let p_clone = Arc::clone(&provider);
    let fetch_task = tokio::spawn(async move { p_clone.fetch(pending, years()).await });

    for _ in 0..60 {
        if provider
            .step_progress_for(&handle_str)
            .is_some_and(|p| p.step == 1 && !p.checking)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // Premature confirm BEFORE signing triggers `CF-12100` ("인증을 완료한 후 다시 시도해 주세요"),
    // which must re-open a fresh JTI and stay on Step 1 instead of crashing with `Unavailable`.
    provider.confirm_for(Some(&handle_str));
    for _ in 0..80 {
        if provider
            .step_progress_for(&handle_str)
            .is_some_and(|p| p.step == 1 && !p.checking && p.retry_count == 1)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let p_after = provider.step_progress_for(&handle_str).unwrap();
    assert_eq!(p_after.step, 1);
    assert!(!p_after.checking);
    assert_eq!(p_after.retry_count, 1);

    // Approve the freshly re-opened JTI and confirm -> succeeds end-to-end.
    let fresh_jti = h.state.last_jti.lock().unwrap().clone().unwrap();
    h.state
        .phones
        .lock()
        .unwrap()
        .insert(fresh_jti, PhoneState::Approved);
    provider.confirm_for(Some(&handle_str));
    let scrape = tokio::time::timeout(Duration::from_secs(5), fetch_task)
        .await
        .expect("recovered fetch completes")
        .unwrap()
        .unwrap();
    assert_eq!(scrape.years.len(), 3);

    // Next, simulate pre-08:00 KST Hometax `CF-12100` ("서비스 이용시간(08:00~22:00)이 아닙니다.")
    // -> classified cleanly as `ProviderError::ServiceHours`.
    h.state
        .fail_proof_income_cf12100_hours
        .store(true, Ordering::Relaxed);
    let pending2 = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    let handle2_str = pending2.handle().to_string();
    let p_clone2 = Arc::clone(&provider);
    let fetch_task2 = tokio::spawn(async move { p_clone2.fetch(pending2, years()).await });
    for _ in 0..60 {
        if provider
            .step_progress_for(&handle2_str)
            .is_some_and(|p| p.step == 1 && !p.checking)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    provider.confirm_for(Some(&handle2_str));
    let err = tokio::time::timeout(Duration::from_secs(5), fetch_task2)
        .await
        .expect("service hours error returns promptly")
        .unwrap()
        .unwrap_err();
    assert_eq!(err, ProviderError::ServiceHours);
    assert_eq!(err.code(), "service_hours");
}

#[tokio::test]
#[ignore = "calls live https://sandbox.codef.io; run with CODEF_SANDBOX_CLIENT_ID/SECRET/PUBLIC_KEY set"]
async fn codef_live_sandbox_smoke() {
    let cfg = CodefConfig::from_env(
        |name| std::env::var(name).ok(),
        Some(CodefEnv::Sandbox),
        false,
    )
    .expect("CODEF sandbox env vars required");
    let provider = CodefProvider::new(cfg).unwrap();
    let sample = Secret::new(Identity {
        name: "홍길동".into(),
        birth_date: BirthDate {
            year: 1990,
            month: 1,
            day: 1,
        },
        phone: "01012345678".into(),
        rrn_back: String::new(),
        include_wetax: false,
        carrier: Carrier::Skt,
    });
    let pending = provider.start(&sample, AuthMethod::Kakao).await.unwrap();
    let scrape = provider.fetch(pending, years()).await.unwrap();
    assert_eq!(scrape.years.len(), 3);
    assert_eq!(
        provider.call_count(),
        enclave::CALLS_PER_PARTNER_THREE_YEARS
    );
    let verified = to_verified_input(
        scrape,
        Answers {
            allowance_to_parents: AllowanceToParents::None,
            rent_by_transfer: RentByTransfer::None,
            other_transfers: OtherTransfers::None,
        },
        NetAssets::new(150_000_000).unwrap(),
    )
    .unwrap();
    assert_eq!(verified.years.as_slice().len(), 3);
}

#[test]
fn provider_is_object_safe() {
    let boxed: Box<dyn Provider> = Box::new(FakeProvider::new());
    drop(boxed);
}
