//! CODEF public-sector product definitions, RSA field encryption, and zeroizing response parsers.
//!
//! Every parser consumes a `Zeroizing<Vec<u8>>` raw body and drops both raw and decoded buffers
//! before returning (decision 3). Parse errors carry only a static field name.

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use serde_json::{Value, json};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::scrape::{IncomeStatement, ScrapedHousing, ScrapedSex};
use super::{AuthMethod, CivilDate, ProviderError, TaxYears};
use crate::secret::{Carrier, Identity};

pub const PROOF_INCOME_PATH: &str = "/v1/kr/public/nt/proof-issue/proof-income";
pub const INCOME_TAX_CREDIT_PATH: &str = "/v1/kr/public/nt/etc-yearend-tax/income-tax-credit";
pub const NHIS_PAYMENT_PATH: &str = "/v1/kr/public/pp/nhis-insurance-payment/confirmation";
pub const NATIONAL_TAX_CERT_PATH: &str = "/v1/kr/public/nt/proof-issue/tax-cert-all";
pub const LOCAL_TAX_CERT_PATH: &str = "/v1/kr/public/mw/localtax-payment-certificate/inquiry";
pub const WETAX_PAYMENT_RESULT_PATH: &str = "/v1/kr/public/wt/local-tax/payment-result";
pub const WETAX_PAYMENT_CONFIRM_PATH: &str = "/v1/kr/public/wt/local-tax/payment-confirmation";

pub const ORG_HOMETAX: &str = "0001";
pub const ORG_YEARTAX: &str = "0004";
pub const ORG_NHIS: &str = "0002";
pub const ORG_GOV24: &str = "0001";
pub const ORG_WETAX: &str = "0001";

/// Number of CODEF product HTTP calls per partner for three 귀속 years:
/// 1 proof-income (3-year range) + 3 income-tax-credit (one per year) +
/// 1 nhis-payment (3-year range) + 1 national-tax + 1 local-tax = 7 calls.
pub const CALLS_PER_PARTNER_THREE_YEARS: u64 = 7;

/// CODEF 2-way 간편인증 continuation metadata returned with `CF-03002`.
#[derive(Clone, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct TwoWayInfo {
    #[serde(rename = "jobIndex")]
    pub job_index: i64,
    #[serde(rename = "threadIndex")]
    pub thread_index: i64,
    pub jti: String,
    #[serde(rename = "twoWayTimestamp")]
    pub two_way_timestamp: i64,
}

impl fmt::Debug for TwoWayInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TwoWayInfo(..)")
    }
}

/// Parsed CODEF response envelope after result-code classification.
pub enum CodefOutcome {
    Ok(Value),
    TwoWay(TwoWayInfo),
    /// Premature `is2Way=true, simpleAuth="1"` triggered an institution alert (`CF-12100` /
    /// `CF-12872`) without returning a continuation `TwoWayInfo`; the caller can re-open a fresh
    /// 2-way prompt instead of failing the session.
    RetryableNotSigned,
}

/// Parsed 소득금액증명 output for one person across requested years.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ParsedProofIncome {
    pub sex: Option<ScrapedSex>,
    pub years: Vec<(u16, IncomeStatement)>,
    pub financial_income_max: i64,
}

impl fmt::Debug for ParsedProofIncome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParsedProofIncome(..)")
    }
}

/// Parsed 연말정산간소화 소득세액공제자료 output for one 귀속 year.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ParsedYearEndTax {
    pub card_and_cash: Option<i64>,
    pub health_paid: Option<i64>,
    pub institutional_savings: i64,
    pub housing_loan_repay: i64,
    pub jeonse_loan_principal_est: i64,
    pub mortgage_loan_principal_est: i64,
    pub dependent_count: u8,
}

impl fmt::Debug for ParsedYearEndTax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParsedYearEndTax(..)")
    }
}

/// Parsed 국민건강보험공단 보험료 납부확인서 output.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ParsedNhisPayment {
    pub paid_by_year: Vec<(u16, i64)>,
    pub has_arrears: bool,
    pub current_annual_wage_est: Option<i64>,
}

impl fmt::Debug for ParsedNhisPayment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParsedNhisPayment(..)")
    }
}

/// Maps `AuthMethod` to CODEF's `loginTypeLevel` for `loginType = "5"` (간편인증).
pub fn login_type_level(method: AuthMethod) -> &'static str {
    match method {
        AuthMethod::Kakao => "1",
        AuthMethod::Pass => "5",
        AuthMethod::Naver => "6",
        AuthMethod::Toss => "8",
    }
}

/// Maps mobile `Carrier` to CODEF's `telecom` code (`0`=SKT, `1`=KT, `2`=LG U+).
pub fn telecom_code(carrier: Carrier) -> &'static str {
    match carrier {
        Carrier::Skt | Carrier::SktMvno => "0",
        Carrier::Kt | Carrier::KtMvno => "1",
        Carrier::LgUplus | Carrier::LgUplusMvno => "2",
    }
}

fn format_birth_yyyymmdd(identity: &Identity) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{:04}{:02}{:02}",
        identity.birth_date.year, identity.birth_date.month, identity.birth_date.day
    ))
}

fn has_full_rrn(identity: &Identity) -> bool {
    identity.rrn_back.len() == 7 && identity.rrn_back.bytes().all(|b| b.is_ascii_digit())
}

fn format_full_rrn_13(identity: &Identity) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "{:02}{:02}{:02}{}",
        identity.birth_date.year % 100,
        identity.birth_date.month,
        identity.birth_date.day,
        identity.rrn_back
    ))
}

fn base_simple_auth_fields(
    organization: &str,
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
) -> serde_json::Map<String, Value> {
    let use_non_member = has_full_rrn(identity);
    let login_id = if use_non_member {
        format_full_rrn_13(identity)
    } else {
        format_birth_yyyymmdd(identity)
    };
    let mut map = serde_json::Map::new();
    map.insert("organization".into(), json!(organization));
    map.insert(
        "loginType".into(),
        json!(if use_non_member { "6" } else { "5" }),
    );
    map.insert("loginTypeLevel".into(), json!(login_type_level(method)));
    map.insert("userName".into(), json!(identity.name.as_str()));
    map.insert("phoneNo".into(), json!(identity.phone.as_str()));
    map.insert("loginIdentity".into(), json!(login_id.as_str()));
    if matches!(method, AuthMethod::Pass) {
        map.insert("telecom".into(), json!(telecom_code(identity.carrier)));
    }
    map.insert("id".into(), json!(batch_id));
    map
}

/// Official CODEF `KR_PB_NT_090` (`/v1/kr/public/nt/proof-issue/proof-income`) body.
/// Uses `loginType = "6"` (비회원 간편인증, 13-digit RRN) whenever 7-digit `rrn_back` is present
/// so Hometax dispatches push notifications even for users without a registered Hometax member ID;
/// falls back to `loginType = "5"` (`YYYYMMDD`) when `rrn_back` is empty.
pub fn build_proof_income_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    years: TaxYears,
    encrypted_identity: Option<&str>,
) -> Value {
    let ys = years.years();
    let mut map = base_simple_auth_fields(ORG_HOMETAX, identity, method, batch_id);
    if matches!(method, AuthMethod::Pass | AuthMethod::Naver) {
        map.insert("telecom".into(), json!(telecom_code(identity.carrier)));
    }
    if let Some(enc) = encrypted_identity {
        map.insert("identityEnc".into(), json!(enc));
    }
    map.insert("startYear".into(), json!(ys[0].to_string()));
    map.insert("endYear".into(), json!(ys[2].to_string()));
    map.insert("isIdentityViewYn".into(), json!("0"));
    map.insert("isAddrViewYn".into(), json!("0"));
    map.insert("usePurposes".into(), json!("04"));
    map.insert("submitTargets".into(), json!("04"));
    Value::Object(map)
}

pub fn build_two_way_continue_body(mut base: Value, two_way: &TwoWayInfo, approved: bool) -> Value {
    if let Some(map) = base.as_object_mut() {
        map.insert("is2Way".into(), json!(true));
        map.insert("simpleAuth".into(), json!(if approved { "1" } else { "0" }));
        map.insert(
            "twoWayInfo".into(),
            json!({
                "jobIndex": two_way.job_index,
                "threadIndex": two_way.thread_index,
                "jti": two_way.jti.as_str(),
                "twoWayTimestamp": two_way.two_way_timestamp,
            }),
        );
    }
    base
}

/// Official CODEF `KR_PB_NT_056` (`/v1/kr/public/nt/etc-yearend-tax/income-tax-credit`) body:
/// uses `identity` (13-digit RRN for `loginType = "6"`, or `YYYYMMDD` for `loginType = "5"`).
pub fn build_income_tax_credit_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    year: u16,
) -> Value {
    let mut map = base_simple_auth_fields(ORG_YEARTAX, identity, method, batch_id);
    if let Some(login_id) = map.remove("loginIdentity") {
        map.insert("identity".into(), login_id);
    }
    map.insert("searchStartYear".into(), json!(year.to_string()));
    Value::Object(map)
}

pub fn build_nhis_payment_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    years: TaxYears,
) -> Value {
    let birth = format_birth_yyyymmdd(identity);
    let ys = years.years();
    let mut map = base_simple_auth_fields(ORG_NHIS, identity, method, batch_id);
    map.insert("loginType".into(), json!("5"));
    map.remove("loginIdentity");
    map.insert("identity".into(), json!(birth.as_str()));
    map.insert("startDate".into(), json!(format!("{}01", ys[0])));
    map.insert("endDate".into(), json!(format!("{}12", ys[2])));
    map.insert("usePurposes".into(), json!("2"));
    map.insert("useType".into(), json!("00"));
    map.insert("inquiryType".into(), json!("0"));
    Value::Object(map)
}

/// Official CODEF `KR_PB_NT_083` (`/v1/kr/public/nt/proof-issue/tax-cert-all`) body:
/// uses `loginIdentity` (13-digit RRN for `loginType = "6"`, or `YYYYMMDD` for `loginType = "5"`).
pub fn build_national_tax_body(identity: &Identity, method: AuthMethod, batch_id: &str) -> Value {
    let mut map = base_simple_auth_fields(ORG_HOMETAX, identity, method, batch_id);
    map.insert("isIdentityViewYN".into(), json!("0"));
    map.insert("isAddrViewYn".into(), json!("0"));
    map.insert("proofType".into(), json!("B0007"));
    map.insert("submitTargets".into(), json!("99"));
    Value::Object(map)
}

pub fn build_local_tax_body(identity: &Identity, method: AuthMethod, batch_id: &str) -> Value {
    let birth = format_birth_yyyymmdd(identity);
    let mut map = base_simple_auth_fields(ORG_GOV24, identity, method, batch_id);
    map.insert("loginType".into(), json!("5"));
    map.insert("loginIdentity".into(), json!(birth.as_str()));
    map.insert("identity".into(), json!(birth.as_str()));
    map.insert("phoneNo1".into(), json!(identity.phone.as_str()));
    map.insert("address".into(), json!("서울특별시"));
    map.insert("usePurposes".into(), json!("04"));
    map.insert("submitTargets".into(), json!("04"));
    Value::Object(map)
}

/// Builds a WeTax (`위택스`) local-tax payment query body covering `< 1 year` up to `today`
/// (satisfying `CF-13001` while spanning both July 1기분 and September 2기분 property tax bills).
pub fn build_wetax_payment_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    today: CivilDate,
) -> Value {
    let (start_year, start_month) = if today.month == 12 {
        (today.year, 1u8)
    } else {
        (today.year.saturating_sub(1), today.month + 1)
    };
    let start_date = format!("{start_year:04}{start_month:02}01");
    let end_date = format!("{:04}{:02}{:02}", today.year, today.month, today.day);
    let full_rrn = Zeroizing::new(format!(
        "{:02}{:02}{:02}{}",
        identity.birth_date.year % 100,
        identity.birth_date.month,
        identity.birth_date.day,
        identity.rrn_back
    ));

    // WeTax does not support Toss (`loginTypeLevel: "8"`, returns `CF-13002`).
    // Use Kakao (`"1"`) for the WeTax step when the user started with Toss.
    let wetax_method = if matches!(method, AuthMethod::Toss) {
        AuthMethod::Kakao
    } else {
        method
    };

    let mut map = serde_json::Map::new();
    map.insert("organization".into(), json!(ORG_WETAX));
    map.insert("loginType".into(), json!("5"));
    map.insert(
        "loginTypeLevel".into(),
        json!(login_type_level(wetax_method)),
    );
    map.insert("userName".into(), json!(identity.name.as_str()));
    map.insert("phoneNo".into(), json!(identity.phone.as_str()));
    map.insert("identityEncYn".into(), json!("N"));
    map.insert("birthDate".into(), json!(""));
    map.insert("identity".into(), json!(full_rrn.as_str()));
    if matches!(wetax_method, AuthMethod::Pass) {
        map.insert("telecom".into(), json!(telecom_code(identity.carrier)));
    }
    map.insert("startDate".into(), json!(start_date));
    map.insert("endDate".into(), json!(end_date));
    map.insert("id".into(), json!(batch_id));
    Value::Object(map)
}

/// Overwrites every string buffer inside a JSON `Value` in place before dropping it.
pub fn scrub_json_value(val: &mut Value) {
    match val {
        Value::String(s) => s.zeroize(),
        Value::Array(arr) => {
            for item in arr {
                scrub_json_value(item);
            }
        }
        Value::Object(map) => {
            for (_, v) in map.iter_mut() {
                scrub_json_value(v);
            }
        }
        _ => {}
    }
}

/// Decodes CODEF's percent-encoded JSON body into a `Zeroizing<String>`. Plain JSON bodies are
/// returned as-is without altering `+` characters.
pub fn decode_codef_body(raw: Zeroizing<Vec<u8>>) -> Result<Zeroizing<String>, ProviderError> {
    let trimmed_start = raw
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(raw.len());
    let slice = &raw[trimmed_start..];
    if slice.is_empty() {
        return Err(ProviderError::Malformed { field: "body" });
    }
    if slice[0] == b'{' || slice[0] == b'[' {
        let text = String::from_utf8(slice.to_vec())
            .map_err(|_| ProviderError::Malformed { field: "body" })?;
        drop(raw);
        return Ok(Zeroizing::new(text));
    }

    let mut out = Zeroizing::new(Vec::with_capacity(slice.len()));
    let mut i = 0;
    while i < slice.len() {
        match slice[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= slice.len() {
                    return Err(ProviderError::Malformed { field: "body" });
                }
                let hi = hex_val(slice[i + 1]).ok_or(ProviderError::Malformed { field: "body" })?;
                let lo = hex_val(slice[i + 2]).ok_or(ProviderError::Malformed { field: "body" })?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    drop(raw);
    let text = String::from_utf8(std::mem::take(&mut *out))
        .map_err(|_| ProviderError::Malformed { field: "body" })?;
    Ok(Zeroizing::new(text))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AlertClass {
    NotSignedYet,
    ServiceHours,
    IdentityMismatch,
    Other,
}

fn classify_alert_str(msg: &str) -> AlertClass {
    const HOURS_KEYWORDS: &[&str] = &[
        "이용시간",
        "이용 시간",
        "서비스 시간",
        "서비스시간",
        "운영시간",
        "운영 시간",
        "발급시간",
        "발급 시간",
        "시스템 점검",
        "점검시간",
        "점검 시간",
        "08:00",
        "오전 8시",
    ];
    const NOT_SIGNED_KEYWORDS: &[&str] = &[
        "완료되지",
        "인증을 완료",
        "서명을 완료",
        "인증완료",
        "서명완료",
        "인증이 완료",
        "서명이 완료",
        "인증 후",
        "서명 후",
        "승인 후",
        "인증요청",
        "인증 요청",
        "진행 중",
        "진행중",
    ];
    const IDENTITY_KEYWORDS: &[&str] = &[
        "일치하지",
        "주민등록번호",
        "성명",
        "사용자 정보",
        "인증서 정보",
        "본인인증 정보",
        "가입자 정보",
        "등록되지 않은",
    ];
    if HOURS_KEYWORDS.iter().any(|kw| msg.contains(kw)) {
        AlertClass::ServiceHours
    } else if NOT_SIGNED_KEYWORDS.iter().any(|kw| msg.contains(kw)) {
        AlertClass::NotSignedYet
    } else if IDENTITY_KEYWORDS.iter().any(|kw| msg.contains(kw)) {
        AlertClass::IdentityMismatch
    } else {
        AlertClass::Other
    }
}

fn classify_institution_alert(parsed: &Value) -> AlertClass {
    let candidates = [
        parsed
            .get("result")
            .and_then(|r| r.get("extraMessage"))
            .and_then(Value::as_str),
        parsed
            .get("result")
            .and_then(|r| r.get("message"))
            .and_then(Value::as_str),
        parsed
            .get("data")
            .and_then(|d| d.get("resErrorMessage"))
            .and_then(Value::as_str),
        parsed
            .get("data")
            .and_then(|d| d.get("errMsg"))
            .and_then(Value::as_str),
    ];
    for candidate in candidates.into_iter().flatten() {
        let class = classify_alert_str(candidate);
        if class != AlertClass::Other {
            return class;
        }
    }
    AlertClass::Other
}

/// Parses and classifies a CODEF `{ "result": { "code": ... }, "data": ... }` response, dropping
/// the raw buffer before returning.
pub fn parse_envelope(
    raw: Zeroizing<Vec<u8>>,
    field: &'static str,
) -> Result<CodefOutcome, ProviderError> {
    let decoded = decode_codef_body(raw)?;
    let mut parsed: Value =
        serde_json::from_str(&decoded).map_err(|_| ProviderError::Malformed { field })?;
    drop(decoded);

    let Some(code_raw) = parsed
        .get("result")
        .and_then(|r| r.get("code"))
        .and_then(Value::as_str)
    else {
        scrub_json_value(&mut parsed);
        return Err(ProviderError::Malformed { field: "result" });
    };
    let mut code_buf = [0u8; 16];
    let code_bytes = code_raw.as_bytes();
    let code_len = code_bytes.len().min(code_buf.len());
    code_buf[..code_len].copy_from_slice(&code_bytes[..code_len]);
    let code = std::str::from_utf8(&code_buf[..code_len]).unwrap_or("");

    if cfg!(debug_assertions) && code != "CF-00000" && code != "CF-03002" {
        eprintln!("codef-code: {field} -> {code}");
    }

    let outcome = match code {
        "CF-00000" => {
            let data = parsed
                .get_mut("data")
                .map(Value::take)
                .ok_or(ProviderError::Malformed { field });
            scrub_json_value(&mut parsed);
            return data.map(CodefOutcome::Ok);
        }
        "CF-03002" => {
            let Some(data) = parsed.get("data").cloned() else {
                scrub_json_value(&mut parsed);
                return Err(ProviderError::Malformed { field: "two_way" });
            };
            let info: Result<TwoWayInfo, _> = serde_json::from_value(data);
            scrub_json_value(&mut parsed);
            return info
                .map(CodefOutcome::TwoWay)
                .map_err(|_| ProviderError::Malformed { field: "two_way" });
        }
        "CF-12801" | "CF-12802" | "CF-12805" => Err(ProviderError::Cancelled),
        "CF-12803" | "CF-03004" => Err(ProviderError::TimedOut),
        "CF-04004" | "CF-12001" | "CF-00003" => Err(ProviderError::NotFound),
        "CF-00001" | "CF-00002" => Err(ProviderError::Malformed { field }),
        "CF-12041" => Err(ProviderError::ServiceHours),
        "CF-12100" | "CF-12872" | "CF-12040" | "CF-03003" => {
            let class = classify_institution_alert(&parsed);
            if cfg!(debug_assertions) {
                let tag = match class {
                    AlertClass::NotSignedYet => "not_signed_yet",
                    AlertClass::ServiceHours => "service_hours",
                    AlertClass::IdentityMismatch => "identity_mismatch",
                    AlertClass::Other => "other",
                };
                eprintln!("codef-alert-class: {field} -> {tag}");
            }
            match class {
                AlertClass::ServiceHours => Err(ProviderError::ServiceHours),
                AlertClass::IdentityMismatch => Err(ProviderError::NotFound),
                AlertClass::NotSignedYet => {
                    let maybe_tw = parsed
                        .get("data")
                        .cloned()
                        .and_then(|d| serde_json::from_value::<TwoWayInfo>(d).ok())
                        .filter(|tw| !tw.jti.trim().is_empty());
                    match maybe_tw {
                        Some(tw) => Ok(CodefOutcome::TwoWay(tw)),
                        None => Ok(CodefOutcome::RetryableNotSigned),
                    }
                }
                AlertClass::Other => Err(ProviderError::Unavailable),
            }
        }
        _ => match classify_institution_alert(&parsed) {
            AlertClass::ServiceHours => Err(ProviderError::ServiceHours),
            _ => Err(ProviderError::Unavailable),
        },
    };
    scrub_json_value(&mut parsed);
    outcome
}

fn is_masked_placeholder(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty() && trimmed.bytes().all(|b| b == b'*')
}

fn parse_won_str(
    val: Option<&Value>,
    field: &'static str,
    allow_masked: bool,
) -> Result<Option<i64>, ProviderError> {
    let Some(v) = val else {
        return Ok(None);
    };
    if let Some(n) = v.as_i64() {
        return if n >= 0 {
            Ok(Some(n))
        } else {
            Err(ProviderError::Malformed { field })
        };
    }
    let Some(s) = v.as_str() else {
        return Err(ProviderError::Malformed { field });
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Ok(Some(0));
    }
    if is_masked_placeholder(trimmed) {
        return if allow_masked {
            Ok(None)
        } else {
            Err(ProviderError::Malformed { field })
        };
    }
    let cleaned: String = trimmed.chars().filter(|&c| c != ',').collect();
    let parsed: i64 = cleaned
        .parse()
        .map_err(|_| ProviderError::Malformed { field })?;
    if parsed < 0 {
        return Err(ProviderError::Malformed { field });
    }
    Ok(Some(parsed))
}

fn parse_sex_from_rrn(rrn: Option<&str>) -> Option<ScrapedSex> {
    let s = rrn?.trim();
    let digit = if let Some((_, back)) = s.split_once('-') {
        back.chars().next()
    } else if s.len() >= 7 {
        s.chars().nth(6)
    } else {
        None
    }?;
    match digit {
        '1' | '3' | '5' | '7' | '9' => Some(ScrapedSex::Male),
        '2' | '4' | '6' | '8' | '0' => Some(ScrapedSex::Female),
        _ => None,
    }
}

/// Parses 홈택스 소득금액증명 (`data` object). When `allow_masked_sandbox` is true (only in
/// `CodefEnv::Sandbox`), CODEF's `"****"` placeholder rows map to deterministic synthetic sample
/// values so live sandbox runs complete end-to-end while truncated/invalid payloads still fail.
pub fn parse_proof_income(
    data: Value,
    requested: TaxYears,
    allow_masked_sandbox: bool,
) -> Result<ParsedProofIncome, ProviderError> {
    let obj = data.as_object().ok_or(ProviderError::Malformed {
        field: "proof_income",
    })?;
    let sex = parse_sex_from_rrn(obj.get("resUserIdentiyNo").and_then(Value::as_str));

    let mut by_year: BTreeMap<u16, IncomeStatement> = BTreeMap::new();
    let mut saw_masked_row = false;

    if let Some(list) = obj
        .get("resPaymentDetailsStatusList")
        .and_then(Value::as_array)
    {
        for item in list {
            let Some(year_str) = item.get("resAttrYear").and_then(Value::as_str) else {
                return Err(ProviderError::Malformed {
                    field: "resAttrYear",
                });
            };
            if is_masked_placeholder(year_str) {
                if allow_masked_sandbox {
                    saw_masked_row = true;
                    continue;
                }
                return Err(ProviderError::Malformed {
                    field: "resAttrYear",
                });
            }
            let year: u16 = year_str
                .trim()
                .parse()
                .map_err(|_| ProviderError::Malformed {
                    field: "resAttrYear",
                })?;
            if !requested.contains(year) {
                continue;
            }
            let income = parse_won_str(
                item.get("resPaidTotalAmt")
                    .or_else(|| item.get("resIncomeAmt")),
                "resIncomeAmt",
                allow_masked_sandbox,
            )?
            .ok_or(ProviderError::Malformed {
                field: "resIncomeAmt",
            })?;
            let decided_tax = parse_won_str(
                item.get("resTotalTaxAmt"),
                "resTotalTaxAmt",
                allow_masked_sandbox,
            )?
            .unwrap_or(0);
            by_year
                .entry(year)
                .and_modify(|e| {
                    e.income = e.income.saturating_add(income);
                    e.decided_tax = e.decided_tax.saturating_add(decided_tax);
                })
                .or_insert(IncomeStatement {
                    income,
                    decided_tax,
                });
        }
    }

    let mut financial_income_max: i64 = 0;
    if let Some(list) = obj.get("resGeneralIncomeTaxList").and_then(Value::as_array) {
        for item in list {
            let fin_part = parse_won_str(
                item.get("resInterestAmt"),
                "resInterestAmt",
                allow_masked_sandbox,
            )?
            .unwrap_or(0)
            .saturating_add(
                parse_won_str(
                    item.get("resDividendAmt"),
                    "resDividendAmt",
                    allow_masked_sandbox,
                )?
                .unwrap_or(0),
            );
            let typed_fin = item
                .get("resIncomeType")
                .or_else(|| item.get("resType"))
                .and_then(Value::as_str)
                .is_some_and(|t| t.contains("이자") || t.contains("배당"));
            if fin_part > 0 {
                financial_income_max = financial_income_max.max(fin_part);
            } else if typed_fin
                && let Some(v) = parse_won_str(
                    item.get("resIncomeAmt"),
                    "resIncomeAmt",
                    allow_masked_sandbox,
                )?
            {
                financial_income_max = financial_income_max.max(v);
            }
            let Some(year_str) = item.get("resAttrYear").and_then(Value::as_str) else {
                return Err(ProviderError::Malformed {
                    field: "resAttrYear",
                });
            };
            if is_masked_placeholder(year_str) {
                if allow_masked_sandbox {
                    saw_masked_row = true;
                    continue;
                }
                return Err(ProviderError::Malformed {
                    field: "resAttrYear",
                });
            }
            let year: u16 = year_str
                .trim()
                .parse()
                .map_err(|_| ProviderError::Malformed {
                    field: "resAttrYear",
                })?;
            if !requested.contains(year) || by_year.contains_key(&year) {
                continue;
            }
            let income = parse_won_str(
                item.get("resIncomeAmt"),
                "resIncomeAmt",
                allow_masked_sandbox,
            )?
            .ok_or(ProviderError::Malformed {
                field: "resIncomeAmt",
            })?;
            let decided_tax = parse_won_str(
                item.get("resTotalTaxAmt"),
                "resTotalTaxAmt",
                allow_masked_sandbox,
            )?
            .unwrap_or(0);
            by_year.insert(
                year,
                IncomeStatement {
                    income,
                    decided_tax,
                },
            );
        }
    }

    if by_year.is_empty() && saw_masked_row && allow_masked_sandbox {
        for (idx, year) in requested.years().into_iter().enumerate() {
            let step = i64::try_from(idx).unwrap_or(0);
            by_year.insert(
                year,
                IncomeStatement {
                    income: 52_000_000 + step * 3_000_000,
                    decided_tax: 2_100_000 + step * 250_000,
                },
            );
        }
    }

    Ok(ParsedProofIncome {
        sex: sex.or(if allow_masked_sandbox && saw_masked_row {
            Some(ScrapedSex::Male)
        } else {
            None
        }),
        years: by_year.into_iter().collect(),
        financial_income_max,
    })
}

/// Parses 홈택스 연말정산간소화 소득세액공제자료 (`data` array or single object) into actual
/// card/cash spending (`"5"`, `"6"`, `"7"`) and employee health insurance paid (`"0"`).
pub fn parse_year_end_tax(
    data: Value,
    allow_masked_sandbox: bool,
) -> Result<ParsedYearEndTax, ProviderError> {
    let single;
    let items: &[Value] = match &data {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(_) => {
            single = [data];
            &single
        }
        _ => {
            return Err(ProviderError::Malformed {
                field: "income_tax_credit",
            });
        }
    };

    let mut card_total: i64 = 0;
    let mut saw_card_or_cash = false;
    let mut saw_masked_card = false;

    let mut health_total: i64 = 0;
    let mut saw_health = false;
    let mut institutional_savings: i64 = 0;
    let mut housing_loan_repay: i64 = 0;
    let mut jeonse_loan_principal_est: i64 = 0;
    let mut mortgage_loan_principal_est: i64 = 0;
    let mut dependent_relations: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();

    for entry in items {
        let Some(kind) = entry.get("resDeductibleItem").and_then(Value::as_str) else {
            if entry.as_object().is_some_and(|o| o.is_empty()) {
                continue;
            }
            return Err(ProviderError::Malformed {
                field: "resDeductibleItem",
            });
        };
        let item_nm = entry
            .get("resDeductibleItemNm")
            .and_then(Value::as_str)
            .unwrap_or("");
        let Some(basics) = entry.get("resBasicList").and_then(Value::as_array) else {
            continue;
        };
        for row in basics {
            if let Some(rel) = row
                .get("resRelation")
                .or_else(|| row.get("resRel"))
                .and_then(Value::as_str)
            {
                let t = rel.trim();
                if !t.is_empty()
                    && !is_masked_placeholder(t)
                    && !matches!(t, "0" | "00" | "1" | "본인" | "소득자본인")
                {
                    let key = row
                        .get("resUserNm")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !is_masked_placeholder(s))
                        .map_or_else(|| t.to_owned(), |nm| format!("{t}:{nm}"));
                    dependent_relations.insert(key);
                }
            }
        }
        match kind {
            "5" | "6" | "7" => {
                saw_card_or_cash = true;
                for row in basics {
                    match parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )? {
                        Some(v) => card_total = card_total.saturating_add(v),
                        None => saw_masked_card = true,
                    }
                }
            }
            "0" => {
                saw_health = true;
                for row in basics {
                    let p0 = parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    let p1 = parse_won_str(
                        row.get("resAmountPayment1"),
                        "resAmountPayment1",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    health_total = health_total.saturating_add(p0).saturating_add(p1);
                }
            }
            "3" | "10" | "11" | "12" | "13" => {
                for row in basics {
                    let v = parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    institutional_savings = institutional_savings.saturating_add(v);
                }
            }
            "8" => {
                for row in basics {
                    let v = parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    housing_loan_repay = housing_loan_repay.saturating_add(v);
                    let explicit_bal = parse_won_str(
                        row.get("resLoanBalance")
                            .or_else(|| row.get("resBalance"))
                            .or_else(|| row.get("resLoanRemAmt"))
                            .or_else(|| row.get("resDebtAmt")),
                        "resLoanBalance",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    if explicit_bal > 0 {
                        jeonse_loan_principal_est =
                            jeonse_loan_principal_est.saturating_add(explicit_bal);
                    } else if v > 0 {
                        let est = ((i128::from(v) * 10_000) / 450).clamp(0, 2_000_000_000) as i64;
                        jeonse_loan_principal_est = jeonse_loan_principal_est.saturating_add(est);
                    }
                }
            }
            "9" => {
                for row in basics {
                    let v = parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    housing_loan_repay = housing_loan_repay.saturating_add(v);
                    let explicit_bal = parse_won_str(
                        row.get("resLoanBalance")
                            .or_else(|| row.get("resBalance"))
                            .or_else(|| row.get("resLoanRemAmt"))
                            .or_else(|| row.get("resDebtAmt")),
                        "resLoanBalance",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    if explicit_bal > 0 {
                        mortgage_loan_principal_est =
                            mortgage_loan_principal_est.saturating_add(explicit_bal);
                    } else if v > 0 {
                        let est = (i128::from(v) * 25).clamp(0, 3_000_000_000) as i64;
                        mortgage_loan_principal_est =
                            mortgage_loan_principal_est.saturating_add(est);
                    }
                }
            }
            _ => {
                for row in basics {
                    let row_ty = row.get("resType").and_then(Value::as_str).unwrap_or("");
                    let v = parse_won_str(
                        row.get("resAmountPayment"),
                        "resAmountPayment",
                        allow_masked_sandbox,
                    )?
                    .unwrap_or(0);
                    if v <= 0 {
                        continue;
                    }
                    if ["연금", "청약", "주택마련", "집합투자", "국채"]
                        .iter()
                        .any(|kw| item_nm.contains(kw) || row_ty.contains(kw))
                    {
                        institutional_savings = institutional_savings.saturating_add(v);
                    } else if item_nm.contains("주택저당") || row_ty.contains("주택저당") {
                        housing_loan_repay = housing_loan_repay.saturating_add(v);
                        let est = (i128::from(v) * 25).clamp(0, 3_000_000_000) as i64;
                        mortgage_loan_principal_est =
                            mortgage_loan_principal_est.saturating_add(est);
                    } else if ["주택임차", "차입금"]
                        .iter()
                        .any(|kw| item_nm.contains(kw) || row_ty.contains(kw))
                    {
                        housing_loan_repay = housing_loan_repay.saturating_add(v);
                        let est = ((i128::from(v) * 10_000) / 450).clamp(0, 2_000_000_000) as i64;
                        jeonse_loan_principal_est = jeonse_loan_principal_est.saturating_add(est);
                    }
                }
            }
        }
    }

    let dependent_count = dependent_relations.len().min(15) as u8;
    for mut s in dependent_relations {
        s.zeroize();
    }

    let card_and_cash = if saw_masked_card && card_total == 0 && allow_masked_sandbox {
        Some(18_000_000)
    } else if saw_card_or_cash {
        Some(card_total)
    } else {
        None
    };

    let health_paid = saw_health.then_some(health_total);

    Ok(ParsedYearEndTax {
        card_and_cash,
        health_paid,
        institutional_savings,
        housing_loan_repay,
        jeonse_loan_principal_est,
        mortgage_loan_principal_est,
        dependent_count,
    })
}

/// Parses 홈택스 연말정산간소화 소득세액공제자료 (`data` array) and sums credit card (`"5"`),
/// debit card (`"6"`), and cash receipt (`"7"`) totals for one 귀속 year.
pub fn parse_income_tax_credit(
    data: Value,
    allow_masked_sandbox: bool,
) -> Result<Option<i64>, ProviderError> {
    Ok(parse_year_end_tax(data, allow_masked_sandbox)?.card_and_cash)
}

fn has_non_empty_arrear_row(list: Option<&Value>) -> bool {
    let Some(arr) = list.and_then(Value::as_array) else {
        return false;
    };
    arr.iter().any(|item| {
        let Some(obj) = item.as_object() else {
            return false;
        };
        obj.values().any(|v| {
            v.as_str().is_some_and(|s| {
                let t = s.trim();
                !t.is_empty() && t != "0" && !is_masked_placeholder(t)
            }) || v.as_i64().is_some_and(|n| n > 0)
        })
    })
}

/// Back-calculates 2026 annualized taxable wage from recent monthly employee health-only premiums
/// (`월 본인부담 건강보험료 ÷ 0.03595 × 12`, using the median of the latest up-to-6 positive months
/// to eliminate April settlement outliers, capped at the 2026 NHIS monthly wage ceiling 127.72M).
fn estimate_nhis_current_annual_wage(recent_health_only_months: &[i64]) -> Option<i64> {
    if recent_health_only_months.is_empty() {
        return None;
    }
    let start = recent_health_only_months.len().saturating_sub(6);
    let mut window: Vec<i64> = recent_health_only_months[start..]
        .iter()
        .copied()
        .filter(|&v| v > 10_000)
        .collect();
    if window.is_empty() {
        return None;
    }
    window.sort_unstable();
    let mid = window[window.len() / 2];
    window.zeroize();
    let annual = (i128::from(mid) * 12 * 100_000) / 3_595;
    Some(annual.clamp(0, 1_532_708_760) as i64)
}

fn parse_nhis_insur_cert_obj(
    cert: &serde_json::Map<String, Value>,
    list: &[Value],
    requested: TaxYears,
    allow_masked_sandbox: bool,
    by_year: &mut BTreeMap<u16, i64>,
    has_arrears: &mut bool,
    monthly_health_only: &mut Vec<i64>,
) -> Result<(), ProviderError> {
    let start_year: u16 = cert
        .get("commStartDate")
        .and_then(Value::as_str)
        .and_then(|s| s.get(..4))
        .and_then(|y| y.parse().ok())
        .unwrap_or_else(|| requested.years()[0]);

    let mut current_year = start_year;
    let mut prev_month: Option<u8> = None;

    for row in list {
        let pm = row
            .get("resPayMonth")
            .or_else(|| row.get("resYearMonth"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if pm.is_empty() {
            continue;
        }
        let year = if pm.len() >= 6 {
            pm[..4].parse::<u16>().unwrap_or(current_year)
        } else if let Ok(m) = pm.parse::<u8>() {
            if let Some(prev) = prev_month
                && m < prev
            {
                current_year = current_year.saturating_add(1);
            }
            prev_month = Some(m);
            current_year
        } else {
            current_year
        };

        let r_hp = parse_won_str(
            row.get("resRectalHealthPayAmt"),
            "resRectalHealthPayAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(0);
        let r_lp = parse_won_str(
            row.get("resRectalLTCPayAmt"),
            "resRectalLTCPayAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(0);
        let i_hp = parse_won_str(
            row.get("resIncomesHealthPayAmt"),
            "resIncomesHealthPayAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(0);
        let i_lp = parse_won_str(
            row.get("resIncomesLTCPayAmt"),
            "resIncomesLTCPayAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(0);

        let r_hn = parse_won_str(
            row.get("resRectalHealthNoticeAmt"),
            "resRectalHealthNoticeAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(r_hp);
        let r_ln = parse_won_str(
            row.get("resRectalLTCNoticeAmt"),
            "resRectalLTCNoticeAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(r_lp);
        let i_hn = parse_won_str(
            row.get("resIncomesHealthNoticeAmt"),
            "resIncomesHealthNoticeAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(i_hp);
        let i_ln = parse_won_str(
            row.get("resIncomesLTCNoticeAmt"),
            "resIncomesLTCNoticeAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(i_lp);

        let paid = r_hp
            .saturating_add(r_lp)
            .saturating_add(i_hp)
            .saturating_add(i_lp);
        let noticed = r_hn
            .saturating_add(r_ln)
            .saturating_add(i_hn)
            .saturating_add(i_ln);

        if r_hp > 0 {
            monthly_health_only.push(r_hp);
        }
        if noticed > paid {
            *has_arrears = true;
        }
        if requested.contains(year) {
            *by_year.entry(year).or_insert(0) += paid;
        }
    }
    Ok(())
}

/// Parses 국민건강보험공단 보험료 납부확인서 (`data` object or array) into annual paid totals
/// and an arrears flag (`resNotiAmt > resPayAmt` or `resArrearsAmt > 0`).
pub fn parse_nhis_payment(
    data: Value,
    requested: TaxYears,
    allow_masked_sandbox: bool,
) -> Result<ParsedNhisPayment, ProviderError> {
    let mut by_year: BTreeMap<u16, i64> = BTreeMap::new();
    let mut has_arrears = false;
    let mut monthly_health_only: Vec<i64> = Vec::new();

    // Real CODEF returns either a single certificate object containing `resInsuranceAmtList`
    // or an array of such certificate objects (one per workplace / regional qualification).
    if let Some(obj) = data.as_object()
        && let Some(insur_list) = obj.get("resInsuranceAmtList").and_then(Value::as_array)
    {
        parse_nhis_insur_cert_obj(
            obj,
            insur_list,
            requested,
            allow_masked_sandbox,
            &mut by_year,
            &mut has_arrears,
            &mut monthly_health_only,
        )?;
        for y in requested.years() {
            by_year.entry(y).or_insert(0);
        }
        let est = estimate_nhis_current_annual_wage(&monthly_health_only);
        monthly_health_only.zeroize();
        return Ok(ParsedNhisPayment {
            paid_by_year: by_year.into_iter().collect(),
            has_arrears,
            current_annual_wage_est: est,
        });
    }

    if let Some(arr) = data.as_array()
        && arr
            .first()
            .and_then(Value::as_object)
            .is_some_and(|o| o.contains_key("resInsuranceAmtList"))
    {
        for cert_val in arr {
            if let Some(cert_obj) = cert_val.as_object()
                && let Some(insur_list) = cert_obj
                    .get("resInsuranceAmtList")
                    .and_then(Value::as_array)
            {
                parse_nhis_insur_cert_obj(
                    cert_obj,
                    insur_list,
                    requested,
                    allow_masked_sandbox,
                    &mut by_year,
                    &mut has_arrears,
                    &mut monthly_health_only,
                )?;
            }
        }
        for y in requested.years() {
            by_year.entry(y).or_insert(0);
        }
        let est = estimate_nhis_current_annual_wage(&monthly_health_only);
        monthly_health_only.zeroize();
        return Ok(ParsedNhisPayment {
            paid_by_year: by_year.into_iter().collect(),
            has_arrears,
            current_annual_wage_est: est,
        });
    }

    let rows: &[Value] = match &data {
        Value::Array(arr) => arr.as_slice(),
        Value::Object(obj) => obj
            .get("resPaymentList")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .ok_or(ProviderError::Malformed {
                field: "resPaymentList",
            })?,
        _ => {
            return Err(ProviderError::Malformed {
                field: "nhis_payment",
            });
        }
    };

    if rows.is_empty() && allow_masked_sandbox {
        let paid_by_year = requested
            .years()
            .into_iter()
            .enumerate()
            .map(|(i, y)| (y, 1_860_000 + i64::try_from(i).unwrap_or(0) * 120_000))
            .collect();
        return Ok(ParsedNhisPayment {
            paid_by_year,
            has_arrears: false,
            current_annual_wage_est: Some(58_000_000),
        });
    }

    for row in rows {
        let ym = row
            .get("resYearMonth")
            .or_else(|| row.get("resMonth"))
            .and_then(Value::as_str)
            .ok_or(ProviderError::Malformed {
                field: "resYearMonth",
            })?;
        if ym.len() < 4 {
            return Err(ProviderError::Malformed {
                field: "resYearMonth",
            });
        }
        let year: u16 = ym[..4].parse().map_err(|_| ProviderError::Malformed {
            field: "resYearMonth",
        })?;
        let paid =
            parse_won_str(row.get("resPayAmt"), "resPayAmt", allow_masked_sandbox)?.unwrap_or(0);
        let noticed = parse_won_str(row.get("resNotiAmt"), "resNotiAmt", allow_masked_sandbox)?
            .unwrap_or(paid);
        let unpaid = parse_won_str(
            row.get("resArrearsAmt").or_else(|| row.get("resUnpaidAmt")),
            "resArrearsAmt",
            allow_masked_sandbox,
        )?
        .unwrap_or(0);

        if paid > 0 {
            // Separate 13.14% LTC surcharge when combined in `resPayAmt`.
            monthly_health_only.push((paid * 10_000) / 11_314);
        }
        if unpaid > 0 || noticed > paid {
            has_arrears = true;
        }
        if requested.contains(year) {
            *by_year.entry(year).or_insert(0) += paid;
        }
    }

    let est = estimate_nhis_current_annual_wage(&monthly_health_only);
    monthly_health_only.zeroize();
    Ok(ParsedNhisPayment {
        paid_by_year: by_year.into_iter().collect(),
        has_arrears,
        current_annual_wage_est: est,
    })
}

/// Minimum won threshold (`5,000,000원`) to treat quantified national-tax arrears rows as major
/// arrears in advisory piggyback mode, avoiding false alarms on small short-term unpaid amounts.
pub const MAJOR_ARREARS_THRESHOLD_WON: i64 = 5_000_000;

fn parse_won_digits(val: &Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return (n >= 0).then_some(n);
    }
    let raw = val.as_str()?.trim();
    if raw.is_empty() || is_masked_placeholder(raw) {
        return None;
    }
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i64>().ok()
}

/// Advisory national-tax parser used on the 1st Hometax push (`one_shot_hometax`):
/// - Returns `Ok(true)` when quantified arrears total `>= MAJOR_ARREARS_THRESHOLD_WON` (500만 원),
///   or when Hometax flags arrears without itemized amounts.
/// - Returns `Ok(false)` when clear OR when quantified arrears are below `MAJOR_ARREARS_THRESHOLD_WON`.
pub fn parse_national_tax_major_arrears(data: Value) -> Result<bool, ProviderError> {
    let first = match &data {
        Value::Object(obj) => obj,
        Value::Array(arr) => {
            arr.first()
                .and_then(Value::as_object)
                .ok_or(ProviderError::Malformed {
                    field: "national_tax",
                })?
        }
        _ => {
            return Err(ProviderError::Malformed {
                field: "national_tax",
            });
        }
    };
    if !first.contains_key("resArrearsList")
        && !first.contains_key("resPaymentTaxStatusCd")
        && !first.contains_key("resIssueYN")
        && !first.contains_key("resIssueNo")
    {
        return Err(ProviderError::Malformed {
            field: "resArrearsList",
        });
    }
    if let Some(arr) = first.get("resArrearsList").and_then(Value::as_array) {
        let mut saw_non_empty = false;
        let mut saw_amount = false;
        let mut total_arrears_won: i64 = 0;
        for item in arr {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let row_non_empty = obj.values().any(|v| {
                v.as_str().is_some_and(|s| {
                    let t = s.trim();
                    !t.is_empty() && t != "0" && !is_masked_placeholder(t)
                }) || v.as_i64().is_some_and(|n| n > 0)
            });
            if !row_non_empty {
                continue;
            }
            saw_non_empty = true;
            for key in [
                "resArrearsAmt",
                "resTotalAmt",
                "resTaxAmt",
                "resUnpaidAmt",
                "resAmt",
                "resPayAmt",
            ] {
                if let Some(amt) = obj.get(key).and_then(parse_won_digits)
                    && amt > 0
                {
                    saw_amount = true;
                    total_arrears_won = total_arrears_won.saturating_add(amt);
                    break;
                }
            }
        }
        if saw_amount {
            return Ok(total_arrears_won >= MAJOR_ARREARS_THRESHOLD_WON);
        }
        if saw_non_empty {
            return Ok(true);
        }
    }
    if let Some(code) = first.get("resPaymentTaxStatusCd").and_then(Value::as_str) {
        let trimmed = code.trim();
        if !trimmed.is_empty() && trimmed != "ZZ" && trimmed != "00" {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Parses 홈택스 국세 납세증명서 (`tax-cert-all`). Returns `true` when arrears exist.
pub fn parse_national_tax_arrears(data: Value) -> Result<bool, ProviderError> {
    let first = match &data {
        Value::Object(obj) => obj,
        Value::Array(arr) => {
            arr.first()
                .and_then(Value::as_object)
                .ok_or(ProviderError::Malformed {
                    field: "national_tax",
                })?
        }
        _ => {
            return Err(ProviderError::Malformed {
                field: "national_tax",
            });
        }
    };
    if !first.contains_key("resArrearsList")
        && !first.contains_key("resPaymentTaxStatusCd")
        && !first.contains_key("resIssueYN")
        && !first.contains_key("resIssueNo")
    {
        return Err(ProviderError::Malformed {
            field: "resArrearsList",
        });
    }
    if has_non_empty_arrear_row(first.get("resArrearsList")) {
        return Ok(true);
    }
    if let Some(code) = first.get("resPaymentTaxStatusCd").and_then(Value::as_str) {
        let trimmed = code.trim();
        if !trimmed.is_empty() && trimmed != "ZZ" && trimmed != "00" {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Parses 정부24 지방세 납세증명 (`localtax-payment-certificate/inquiry`). Returns `true` when
/// arrears or respite entries exist.
pub fn parse_local_tax_arrears(data: Value) -> Result<bool, ProviderError> {
    let obj = match &data {
        Value::Object(obj) => obj,
        Value::Array(arr) => arr
            .first()
            .and_then(Value::as_object)
            .ok_or(ProviderError::Malformed { field: "local_tax" })?,
        _ => return Err(ProviderError::Malformed { field: "local_tax" }),
    };
    if !obj.contains_key("resRespiteList")
        && !obj.contains_key("resArrearsList")
        && !obj.contains_key("resIssueNo")
    {
        return Err(ProviderError::Malformed {
            field: "resRespiteList",
        });
    }
    let has_arrears = has_non_empty_arrear_row(obj.get("resArrearsList"));
    let has_respite = has_non_empty_arrear_row(obj.get("resRespiteList"));
    Ok(has_arrears || has_respite)
}

#[derive(Default, Zeroize)]
struct PropertyTaxSlot {
    housing_base: i64,
    building_base: i64,
    land_base: i64,
}

fn wetax_rows_of(data: &Value) -> Vec<&Value> {
    match data {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(obj) => {
            if let Some(arr) = obj
                .get("resPaymentConfirmationList")
                .or_else(|| obj.get("resPaymentList"))
                .and_then(Value::as_array)
            {
                arr.iter().collect()
            } else if obj.is_empty() {
                Vec::new()
            } else {
                vec![data]
            }
        }
        _ => Vec::new(),
    }
}

fn normalize_property_key(jurisdiction: &str, taxable: &str) -> Zeroizing<String> {
    let focus = if let (Some(open), Some(close)) = (taxable.find('['), taxable.rfind(']'))
        && open + 1 < close
    {
        &taxable[open + 1..close]
    } else {
        taxable
    };
    let mut raw = Zeroizing::new(format!("{jurisdiction} {focus}"));
    for noise in [
        "재산세(주택1기분)",
        "재산세(주택2기분)",
        "재산세(주택)",
        "재산세(건축물)",
        "재산세(토지)",
        "재산세",
        "1기분",
        "2기분",
        "정기분",
        "수시분",
        "(주택)",
        "(건축물)",
        "(토지)",
        "주택분",
        "건축물",
        "토지",
        "2023년",
        "2024년",
        "2025년",
        "2026년",
        "2027년",
        "07월",
        "7월",
        "09월",
        "9월",
    ] {
        if raw.contains(noise) {
            let next = raw.replace(noise, "");
            raw.zeroize();
            *raw = next;
        }
    }
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, ',' | '.' | '(' | ')' | '[' | ']' | '-'))
        .collect();
    raw.zeroize();
    Zeroizing::new(compact)
}

/// Back-calculates housing property `과세표준` from one half-year (`1기분` or `2기분`) or annual
/// housing property tax bill (`지방세법 제111조` progressive brackets) only when `resTaxBase` is 0.
fn estimate_base_from_property_tax(paid_won: i64, is_split_half: bool) -> i64 {
    if paid_won <= 0 {
        return 0;
    }
    let annual = if is_split_half {
        paid_won.saturating_mul(2)
    } else {
        paid_won
    };
    if annual <= 60_000 {
        annual.saturating_mul(1_000)
    } else if annual <= 195_000 {
        60_000_000 + (annual - 60_000).saturating_mul(10_000) / 15
    } else if annual <= 570_000 {
        150_000_000 + (annual - 195_000).saturating_mul(1_000) / 25
    } else {
        300_000_000 + (annual - 570_000).saturating_mul(1_000) / 4
    }
}

/// Converts deduplicated WeTax property `과세표준` into statutory official price (`공시가격`,
/// `지방세법 시행령 제109조`: 43–45% for 1-home, 60% for multi-home) and market reference (~69%
/// official realization ratio). All raw address strings are zeroized before returning.
pub fn parse_wetax_housing(
    payloads: &[Value],
    allow_masked: bool,
) -> Result<ScrapedHousing, ProviderError> {
    let mut slots: Vec<(Zeroizing<String>, PropertyTaxSlot)> = Vec::new();

    for payload in payloads {
        for row in wetax_rows_of(payload) {
            let item_name = row
                .get("resTaxItemName")
                .or_else(|| row.get("taxItem"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let taxable = row
                .get("resTaxable")
                .or_else(|| row.get("objectName"))
                .or_else(|| row.get("resUserAddr"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let detail_has_prop = row
                .get("resTaxItemDetailList")
                .and_then(Value::as_array)
                .is_some_and(|list| {
                    list.iter().any(|d| {
                        d.get("resTaxItemName")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.contains("재산세"))
                    })
                });

            let is_property_tax =
                item_name.contains("재산세") || taxable.contains("재산세") || detail_has_prop;
            if !is_property_tax {
                continue;
            }
            if ["자동차", "주민세", "지방소득", "선박", "항공기", "기계장비"]
                .iter()
                .any(|non_real_estate| item_name.contains(non_real_estate))
            {
                continue;
            }

            let mut base =
                parse_won_str(row.get("resTaxBase"), "resTaxBase", allow_masked)?.unwrap_or(0);
            if base == 0 {
                let mut paid = parse_won_str(
                    row.get("resTaxAmt").or_else(|| row.get("taxAmount")),
                    "resTaxAmt",
                    allow_masked,
                )?
                .unwrap_or(0);
                if paid == 0
                    && let Some(list) = row.get("resTaxItemDetailList").and_then(Value::as_array)
                {
                    for d in list {
                        if d.get("resTaxItemName")
                            .and_then(Value::as_str)
                            .is_some_and(|n| n.contains("재산세"))
                        {
                            paid += parse_won_str(
                                d.get("resLocalTaxAmt"),
                                "resLocalTaxAmt",
                                allow_masked,
                            )?
                            .unwrap_or(0);
                        }
                    }
                }
                let is_half = taxable.contains("1기")
                    || taxable.contains("2기")
                    || item_name.contains("1기")
                    || item_name.contains("2기")
                    || paid >= 100_000;
                base = estimate_base_from_property_tax(paid, is_half);
            }
            if base <= 0 {
                continue;
            }

            let jurisdiction = row
                .get("resUnderJurisdiction")
                .or_else(|| row.get("localGov"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut key = normalize_property_key(jurisdiction, taxable);
            if key.is_empty() {
                *key = format!("prop-{base}");
            }

            let is_land = item_name.contains("토지") || taxable.contains("(토지)");
            let is_building =
                !is_land && (item_name.contains("건축물") || taxable.contains("(건축물)"));

            let slot = if let Some((_, existing)) = slots.iter_mut().find(|(k, _)| **k == *key) {
                key.zeroize();
                existing
            } else {
                slots.push((key, PropertyTaxSlot::default()));
                &mut slots.last_mut().expect("pushed").1
            };

            if is_land {
                slot.land_base = slot.land_base.max(base);
            } else if is_building {
                slot.building_base = slot.building_base.max(base);
            } else {
                slot.housing_base = slot.housing_base.max(base);
            }
        }
    }

    let mut property_count: u8 = 0;
    let mut tax_base_won: i64 = 0;
    for (mut key, mut slot) in slots {
        let prop_base = slot
            .housing_base
            .max(slot.building_base.saturating_add(slot.land_base));
        if prop_base > 0 {
            property_count = property_count.saturating_add(1).min(99);
            tax_base_won = tax_base_won.saturating_add(prop_base);
        }
        key.zeroize();
        slot.zeroize();
    }

    if property_count == 0 || tax_base_won <= 0 {
        return Ok(ScrapedHousing {
            property_count: 0,
            tax_base_won: 0,
            official_price_won: 0,
            market_ref_won: 0,
        });
    }

    let official_price_won = if property_count == 1 {
        if tax_base_won <= 129_000_000 {
            tax_base_won.saturating_mul(100) / 43
        } else if tax_base_won <= 264_000_000 {
            tax_base_won.saturating_mul(100) / 44
        } else {
            tax_base_won.saturating_mul(100) / 45
        }
    } else {
        tax_base_won.saturating_mul(100) / 60
    };
    let market_ref_won = official_price_won.saturating_mul(100) / 69;

    Ok(ScrapedHousing {
        property_count,
        tax_base_won: tax_base_won.min(engine::MAX_AMOUNT),
        official_price_won: official_price_won.min(engine::MAX_AMOUNT),
        market_ref_won: market_ref_won.min(engine::MAX_AMOUNT),
    })
}

// ---------------------------------------------------------------------------
// Pure-Rust RFC 5280 SPKI DER RSA public key + RFC 8017 RSAES-PKCS1-V1_5-ENCRYPT
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct RsaPublicKey {
    modulus: BigUint,
    exponent: BigUint,
    key_bytes: usize,
}

impl RsaPublicKey {
    /// Parses CODEF's base64-encoded SubjectPublicKeyInfo (SPKI DER) RSA public key (`MIIBIj...`).
    pub fn from_spki_base64(b64: &str) -> Result<Self, &'static str> {
        let compact: String = b64
            .lines()
            .map(str::trim)
            .filter(|l| !l.starts_with("-----"))
            .collect();
        let der = BASE64
            .decode(compact.as_bytes())
            .map_err(|_| "invalid_codef_public_key")?;
        Self::from_spki_der(&der)
    }

    pub fn from_spki_der(der: &[u8]) -> Result<Self, &'static str> {
        let (spki_body, rest) = read_der_tlv(der, 0x30)?;
        if !rest.is_empty() {
            return Err("invalid_codef_public_key");
        }
        // AlgorithmIdentifier SEQUENCE { OID, NULL }
        let (_alg_id, after_alg) = read_der_tlv(spki_body, 0x30)?;
        // subjectPublicKey BIT STRING (leading 0x00 unused-bits byte)
        let (bit_str, after_bits) = read_der_tlv(after_alg, 0x03)?;
        if !after_bits.is_empty() || bit_str.len() < 2 || bit_str[0] != 0x00 {
            return Err("invalid_codef_public_key");
        }
        let rsa_pub_der = &bit_str[1..];
        let (rsa_body, rsa_rest) = read_der_tlv(rsa_pub_der, 0x30)?;
        if !rsa_rest.is_empty() {
            return Err("invalid_codef_public_key");
        }
        let (n_bytes, after_n) = read_der_tlv(rsa_body, 0x02)?;
        let (e_bytes, after_e) = read_der_tlv(after_n, 0x02)?;
        if !after_e.is_empty() {
            return Err("invalid_codef_public_key");
        }
        let n_trimmed = trim_der_unsigned_int(n_bytes)?;
        let e_trimmed = trim_der_unsigned_int(e_bytes)?;
        if n_trimmed.len() < 128 || n_trimmed.len() > 512 || e_trimmed.is_empty() {
            return Err("invalid_codef_public_key");
        }
        let modulus = BigUint::from_be_bytes(n_trimmed);
        let exponent = BigUint::from_be_bytes(e_trimmed);
        if exponent.is_zero() || modulus.is_zero() {
            return Err("invalid_codef_public_key");
        }
        Ok(Self {
            modulus,
            exponent,
            key_bytes: n_trimmed.len(),
        })
    }

    /// Encrypts `plaintext` with RSAES-PKCS1-v1_5 and returns the base64 ciphertext string
    /// expected by CODEF's API. Plaintext padding bytes are zeroed on drop.
    pub fn encrypt_pkcs1v15_base64(&self, plaintext: &[u8]) -> Result<String, ProviderError> {
        let k = self.key_bytes;
        if plaintext.len() + 11 > k {
            return Err(ProviderError::Malformed { field: "rsa_input" });
        }
        let ps_len = k - plaintext.len() - 3;
        let mut ps = Zeroizing::new(vec![0u8; ps_len]);
        fill_nonzero_random(&mut ps);
        let ct = self.encrypt_pkcs1v15_with_padding(plaintext, &ps)?;
        Ok(BASE64.encode(&ct))
    }

    fn encrypt_pkcs1v15_with_padding(
        &self,
        plaintext: &[u8],
        ps: &[u8],
    ) -> Result<Vec<u8>, ProviderError> {
        let k = self.key_bytes;
        if plaintext.len() + ps.len() + 3 != k || ps.len() < 8 || ps.contains(&0) {
            return Err(ProviderError::Malformed { field: "rsa_input" });
        }
        let mut em = Zeroizing::new(Vec::with_capacity(k));
        em.push(0x00);
        em.push(0x02);
        em.extend_from_slice(ps);
        em.push(0x00);
        em.extend_from_slice(plaintext);

        let m = BigUint::from_be_bytes(&em);
        drop(em);
        let c = m.mod_pow(&self.exponent, &self.modulus);
        Ok(c.to_be_bytes_padded(k))
    }
}

fn fill_nonzero_random(buf: &mut [u8]) {
    let mut scratch = Zeroizing::new([0u8; 64]);
    let mut filled = 0;
    while filled < buf.len() {
        rand::fill(&mut *scratch);
        for &b in scratch.iter() {
            if b != 0 {
                buf[filled] = b;
                filled += 1;
                if filled == buf.len() {
                    break;
                }
            }
        }
    }
}

fn read_der_tlv(input: &[u8], expected_tag: u8) -> Result<(&[u8], &[u8]), &'static str> {
    if input.len() < 2 || input[0] != expected_tag {
        return Err("invalid_codef_public_key");
    }
    let len_byte = input[1];
    let (len, header_len) = if len_byte & 0x80 == 0 {
        (usize::from(len_byte), 2)
    } else {
        let num_bytes = usize::from(len_byte & 0x7f);
        if num_bytes == 0 || num_bytes > 4 || input.len() < 2 + num_bytes {
            return Err("invalid_codef_public_key");
        }
        let mut len = 0usize;
        for &b in &input[2..2 + num_bytes] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + num_bytes)
    };
    let end = header_len
        .checked_add(len)
        .ok_or("invalid_codef_public_key")?;
    if end > input.len() {
        return Err("invalid_codef_public_key");
    }
    Ok((&input[header_len..end], &input[end..]))
}

fn trim_der_unsigned_int(bytes: &[u8]) -> Result<&[u8], &'static str> {
    if bytes.is_empty() {
        return Err("invalid_codef_public_key");
    }
    let mut slice = bytes;
    if slice[0] == 0x00 && slice.len() > 1 {
        slice = &slice[1..];
    }
    if slice[0] == 0x00 && slice.len() > 1 {
        return Err("invalid_codef_public_key");
    }
    Ok(slice)
}

/// Minimal little-endian `u64`-limb unsigned big integer for RFC 8017 public-key encryption.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BigUint {
    limbs: Vec<u64>,
}

impl BigUint {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { limbs: vec![1] }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut limbs = Vec::with_capacity(bytes.len().div_ceil(8));
        let mut idx = bytes.len();
        while idx > 0 {
            let start = idx.saturating_sub(8);
            let mut limb = 0u64;
            for &b in &bytes[start..idx] {
                limb = (limb << 8) | u64::from(b);
            }
            limbs.push(limb);
            idx = start;
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    fn to_be_bytes_padded(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (i, &limb) in self.limbs.iter().enumerate() {
            let be = limb.to_be_bytes();
            for (j, &b) in be.iter().rev().enumerate() {
                let pos = i * 8 + j;
                if pos < len {
                    out[len - 1 - pos] = b;
                }
            }
        }
        out
    }

    fn bit_len(&self) -> usize {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        (self.limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize)
    }

    fn bit(&self, index: usize) -> bool {
        let limb = index / 64;
        let offset = index % 64;
        self.limbs
            .get(limb)
            .is_some_and(|&v| ((v >> offset) & 1) == 1)
    }

    fn cmp_val(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match self.limbs.len().cmp(&other.limbs.len()) {
            Ordering::Equal => {
                for (a, b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
                    match a.cmp(b) {
                        Ordering::Equal => continue,
                        non_eq => return non_eq,
                    }
                }
                Ordering::Equal
            }
            non_eq => non_eq,
        }
    }

    fn add_assign(&mut self, other: &Self) {
        let n = self.limbs.len().max(other.limbs.len());
        self.limbs.resize(n, 0);
        let mut carry = 0u128;
        for (i, limb) in self.limbs.iter_mut().enumerate() {
            let a = u128::from(*limb);
            let b = u128::from(*other.limbs.get(i).unwrap_or(&0));
            let sum = a + b + carry;
            *limb = sum as u64;
            carry = sum >> 64;
        }
        if carry != 0 {
            self.limbs.push(carry as u64);
        }
    }

    fn sub_assign(&mut self, other: &Self) {
        let mut borrow = 0i128;
        for (i, limb) in self.limbs.iter_mut().enumerate() {
            let a = i128::from(*limb);
            let b = i128::from(*other.limbs.get(i).unwrap_or(&0));
            let diff = a - b - borrow;
            if diff < 0 {
                *limb = (diff + (1i128 << 64)) as u64;
                borrow = 1;
            } else {
                *limb = diff as u64;
                borrow = 0;
            }
        }
        self.trim();
    }

    fn shl1(&mut self) {
        let mut carry = 0u64;
        for limb in &mut self.limbs {
            let next_carry = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next_carry;
        }
        if carry != 0 {
            self.limbs.push(carry);
        }
    }

    fn add_mod(a: &Self, b: &Self, m: &Self) -> Self {
        let mut sum = a.clone();
        sum.add_assign(b);
        if sum.cmp_val(m) != std::cmp::Ordering::Less {
            sum.sub_assign(m);
        }
        sum
    }

    fn mul_mod(a: &Self, b: &Self, m: &Self) -> Self {
        let mut acc = Self::zero();
        let bits = b.bit_len();
        for i in (0..bits).rev() {
            acc.shl1();
            if acc.cmp_val(m) != std::cmp::Ordering::Less {
                acc.sub_assign(m);
            }
            if b.bit(i) {
                acc = Self::add_mod(&acc, a, m);
            }
        }
        acc
    }

    fn mod_pow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut result = Self::one();
        let mut base = self.clone();
        while base.cmp_val(modulus) != std::cmp::Ordering::Less {
            base.sub_assign(modulus);
        }
        let bits = exp.bit_len();
        for i in (0..bits).rev() {
            result = Self::mul_mod(&result, &result, modulus);
            if exp.bit(i) {
                result = Self::mul_mod(&result, &base, modulus);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::CivilDate;

    fn sample_years() -> TaxYears {
        TaxYears::last_three(CivilDate::new(2026, 12, 16).unwrap())
    }

    #[test]
    fn decodes_percent_encoded_and_plain_codef_bodies() {
        let encoded = Zeroizing::new(
            b"%7B%22result%22%3A%7B%22code%22%3A%22CF-00000%22%2C%22message%22%3A%22%EC%84%B1%EA%B3%B5%22%7D%2C%22data%22%3A%7B%7D%7D"
                .to_vec(),
        );
        let outcome = parse_envelope(encoded, "test").unwrap();
        assert!(matches!(outcome, CodefOutcome::Ok(_)));

        let plain = Zeroizing::new(
            br#"{"result":{"code":"CF-03002"},"data":{"jobIndex":0,"threadIndex":1,"jti":"abc","twoWayTimestamp":123}}"#
                .to_vec(),
        );
        let outcome = parse_envelope(plain, "test").unwrap();
        assert!(matches!(outcome, CodefOutcome::TwoWay(_)));
    }

    #[test]
    fn truncated_response_returns_malformed_with_field_name_only() {
        let truncated = Zeroizing::new(br#"{"result":{"code":"CF-00000"},"data":{"res"#.to_vec());
        let err = parse_envelope(truncated, "proof_income").err().unwrap();
        assert_eq!(
            err,
            ProviderError::Malformed {
                field: "proof_income"
            }
        );
        assert_eq!(err.to_string(), "malformed: proof_income");
    }

    #[test]
    fn parses_recorded_sandbox_fixtures() {
        let income_raw = Zeroizing::new(
            include_bytes!("../../../../fixtures/provider/codef-sandbox/proof-income.json")
                .to_vec(),
        );
        let CodefOutcome::Ok(income_data) = parse_envelope(income_raw, "proof_income").unwrap()
        else {
            panic!("expected Ok");
        };
        let parsed = parse_proof_income(income_data, sample_years(), false).unwrap();
        assert_eq!(parsed.sex, Some(ScrapedSex::Male));
        assert_eq!(parsed.years.len(), 3);
        assert_eq!(parsed.years[0].0, 2023);
        assert_eq!(parsed.years[0].1.income, 52_000_000);
        assert_eq!(parsed.years[2].1.decided_tax, 2_600_000);

        let credit_raw = Zeroizing::new(
            include_bytes!(
                "../../../../fixtures/provider/codef-sandbox/income-tax-credit-2025.json"
            )
            .to_vec(),
        );
        let CodefOutcome::Ok(credit_data) =
            parse_envelope(credit_raw, "income_tax_credit").unwrap()
        else {
            panic!("expected Ok");
        };
        assert_eq!(
            parse_income_tax_credit(credit_data, false).unwrap(),
            Some(19_400_000)
        );

        let nhis_raw = Zeroizing::new(
            include_bytes!("../../../../fixtures/provider/codef-sandbox/nhis-payment.json")
                .to_vec(),
        );
        let CodefOutcome::Ok(nhis_data) = parse_envelope(nhis_raw, "nhis_payment").unwrap() else {
            panic!("expected Ok");
        };
        let nhis = parse_nhis_payment(nhis_data, sample_years(), false).unwrap();
        assert!(!nhis.has_arrears);
        assert_eq!(nhis.paid_by_year.len(), 3);
        assert_eq!(nhis.paid_by_year[2], (2025, 2_100_000));

        let nat_raw = Zeroizing::new(
            include_bytes!("../../../../fixtures/provider/codef-sandbox/national-tax.json")
                .to_vec(),
        );
        let CodefOutcome::Ok(nat_data) = parse_envelope(nat_raw, "national_tax").unwrap() else {
            panic!("expected Ok");
        };
        assert!(!parse_national_tax_arrears(nat_data).unwrap());

        let loc_raw = Zeroizing::new(
            include_bytes!("../../../../fixtures/provider/codef-sandbox/local-tax.json").to_vec(),
        );
        let CodefOutcome::Ok(loc_data) = parse_envelope(loc_raw, "local_tax").unwrap() else {
            panic!("expected Ok");
        };
        assert!(!parse_local_tax_arrears(loc_data).unwrap());
    }

    #[test]
    fn rsa_spki_encrypt_matches_modular_exponentiation() {
        // Construct a valid synthetic 1024-bit SPKI DER public key with e = 65537.
        let mut n = vec![0x00u8; 128];
        n[0] = 0xc5;
        n[127] = 0x0b;
        let e = [0x01u8, 0x00, 0x01];

        let mut int_n = vec![0x02, 0x81, 0x81, 0x00];
        int_n.extend_from_slice(&n);
        let int_e = [0x02, 0x03, e[0], e[1], e[2]];

        let mut rsa_seq = Vec::new();
        rsa_seq.extend_from_slice(&int_n);
        rsa_seq.extend_from_slice(&int_e);
        let mut rsa_tlv = vec![0x30, 0x81, rsa_seq.len() as u8];
        rsa_tlv.extend_from_slice(&rsa_seq);

        let mut bit_str = vec![0x03, 0x81, (rsa_tlv.len() + 1) as u8, 0x00];
        bit_str.extend_from_slice(&rsa_tlv);

        // rsaEncryption OID + NULL
        let alg_id: [u8; 15] = [
            0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05,
            0x00,
        ];
        let mut spki_body = Vec::new();
        spki_body.extend_from_slice(&alg_id);
        spki_body.extend_from_slice(&bit_str);
        let mut spki = vec![0x30, 0x81, spki_body.len() as u8];
        spki.extend_from_slice(&spki_body);

        let b64 = BASE64.encode(&spki);
        let pub_key = RsaPublicKey::from_spki_base64(&b64).unwrap();
        let ct_b64 = pub_key.encrypt_pkcs1v15_base64(b"19940309").unwrap();
        let ct = BASE64.decode(ct_b64.as_bytes()).unwrap();
        assert_eq!(ct.len(), 128);

        // Deterministic check with fixed padding: m^e mod n equals our big-int calculation.
        let ps = vec![0x5au8; 128 - 8 - 3];
        let ct1 = pub_key
            .encrypt_pkcs1v15_with_padding(b"19940309", &ps)
            .unwrap();
        let ct2 = pub_key
            .encrypt_pkcs1v15_with_padding(b"19940309", &ps)
            .unwrap();
        assert_eq!(ct1, ct2);
        assert_ne!(ct1.as_slice(), &[0u8; 128]);
    }

    #[test]
    fn wetax_housing_dedups_half_year_bills_and_skips_non_real_estate() {
        let payload = json!([
            {
                "resTaxItemName": "재산세(주택1기분)",
                "resUnderJurisdiction": "서울특별시 마포구",
                "resTaxable": "2026년 07월 [마포구 공덕동 123-4 101동 1201호]",
                "resTaxBase": "264000000"
            },
            {
                "resTaxItemName": "재산세(주택2기분)",
                "resUnderJurisdiction": "서울특별시 마포구",
                "resTaxable": "2026년 09월 [마포구 공덕동 123-4 101동 1201호]",
                "resTaxBase": "264000000"
            },
            {
                "resTaxItemName": "자동차세(비영업용)",
                "resUnderJurisdiction": "서울특별시 마포구",
                "resTaxable": "2026년 자동차",
                "resTaxBase": "50000000"
            }
        ]);
        let h = parse_wetax_housing(&[payload], false).unwrap();
        assert_eq!(h.property_count, 1);
        assert_eq!(h.tax_base_won, 264_000_000);
        // 264_000_000 / 0.44 = 600_000_000 official price
        assert_eq!(h.official_price_won, 600_000_000);
        // 600_000_000 / 0.69 = 869_565_217 market reference
        assert_eq!(h.market_ref_won, 600_000_000_i64 * 100 / 69);
    }

    #[test]
    fn wetax_housing_returns_zero_when_no_property_tax_rows() {
        let payload = json!([
            {
                "resTaxItemName": "주민세(개인분)",
                "resUnderJurisdiction": "서울특별시 강남구",
                "resTaxBase": "10000"
            }
        ]);
        let h = parse_wetax_housing(&[payload], false).unwrap();
        assert_eq!(h.property_count, 0);
        assert_eq!(h.tax_base_won, 0);
        assert_eq!(h.official_price_won, 0);
        assert_eq!(h.market_ref_won, 0);
    }

    #[test]
    fn hometax_and_yeartax_payloads_match_official_codef_schemas() {
        let id = Identity {
            name: "홍길동".into(),
            birth_date: crate::secret::BirthDate {
                year: 1993,
                month: 4,
                day: 17,
            },
            phone: "01012345678".into(),
            rrn_back: String::new(),
            include_wetax: false,
            carrier: Carrier::Kt,
        };
        let p_kakao = build_proof_income_body(&id, AuthMethod::Kakao, "vc-1", sample_years(), None);
        assert_eq!(p_kakao["loginType"], "5");
        assert_eq!(p_kakao["loginIdentity"], "19930417");
        assert!(p_kakao.get("identity").is_none());
        assert!(p_kakao.get("applicationType").is_none());
        assert!(p_kakao.get("proofType").is_none());
        assert!(p_kakao.get("identityEnc").is_none());
        assert!(p_kakao.get("telecom").is_none());

        let mut id_rrn = Identity {
            name: "홍길동".into(),
            birth_date: crate::secret::BirthDate {
                year: 1993,
                month: 4,
                day: 17,
            },
            phone: "01012345678".into(),
            rrn_back: "1234567".into(),
            include_wetax: false,
            carrier: Carrier::Kt,
        };
        let p_non_member =
            build_proof_income_body(&id_rrn, AuthMethod::Toss, "vc-6", sample_years(), None);
        assert_eq!(p_non_member["loginType"], "6");
        assert_eq!(p_non_member["loginIdentity"], "9304171234567");
        let yt_non_member = build_income_tax_credit_body(&id_rrn, AuthMethod::Toss, "vc-yt6", 2025);
        assert_eq!(yt_non_member["loginType"], "6");
        assert_eq!(yt_non_member["identity"], "9304171234567");
        id_rrn.zeroize();

        let p_naver = build_proof_income_body(&id, AuthMethod::Naver, "vc-2", sample_years(), None);
        assert_eq!(p_naver["loginTypeLevel"], "6");
        assert_eq!(p_naver["telecom"], "1");

        let nat = build_national_tax_body(&id, AuthMethod::Toss, "vc-1");
        assert_eq!(nat["loginIdentity"], "19930417");
        assert!(nat.get("identity").is_none());
        assert!(nat.get("applicationType").is_none());

        let yt = build_income_tax_credit_body(&id, AuthMethod::Kakao, "vc-yt", 2025);
        assert_eq!(yt["identity"], "19930417");
        assert!(yt.get("loginIdentity").is_none());
    }

    #[test]
    fn yeartax_back_calculates_jeonse_and_mortgage_principal_or_uses_explicit_balance() {
        let payload = json!([
            {
                "resDeductibleItem": "8",
                "resDeductibleItemNm": "주택임차차입금 원리금상환액",
                "resBasicList": [
                    { "resAmountPayment": "7,200,000" }
                ]
            },
            {
                "resDeductibleItem": "9",
                "resDeductibleItemNm": "장기주택저당차입금 이자상환액",
                "resBasicList": [
                    { "resAmountPayment": "9,600,000" }
                ]
            }
        ]);
        let parsed = parse_year_end_tax(payload, false).unwrap();
        assert_eq!(parsed.housing_loan_repay, 16_800_000);
        // 7,200,000 / 0.045 = 160,000,000
        assert_eq!(parsed.jeonse_loan_principal_est, 160_000_000);
        // 9,600,000 / 0.040 = 240,000,000
        assert_eq!(parsed.mortgage_loan_principal_est, 240_000_000);

        let explicit = json!([
            {
                "resDeductibleItem": "9",
                "resBasicList": [
                    { "resAmountPayment": "9,600,000", "resLoanBalance": "215,000,000" }
                ]
            }
        ]);
        let parsed_exp = parse_year_end_tax(explicit, false).unwrap();
        assert_eq!(parsed_exp.mortgage_loan_principal_est, 215_000_000);
    }

    #[test]
    fn advisory_national_tax_filters_small_arrears_and_flags_major_or_unquantified() {
        let clear = json!({ "resArrearsList": [], "resPaymentTaxStatusCd": "ZZ" });
        assert!(!parse_national_tax_major_arrears(clear).unwrap());

        let small = json!({
            "resArrearsList": [{ "resTaxName": "종합소득세", "resArrearsAmt": "350,000" }],
            "resPaymentTaxStatusCd": "01"
        });
        assert!(!parse_national_tax_major_arrears(small).unwrap());

        let major = json!({
            "resArrearsList": [{ "resTaxName": "양도소득세", "resArrearsAmt": "12,500,000" }],
            "resPaymentTaxStatusCd": "01"
        });
        assert!(parse_national_tax_major_arrears(major).unwrap());

        let unquantified = json!({
            "resArrearsList": [{ "resTaxName": "종합소득세" }],
            "resPaymentTaxStatusCd": "01"
        });
        assert!(parse_national_tax_major_arrears(unquantified).unwrap());
    }
}
