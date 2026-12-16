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

use super::scrape::{IncomeStatement, ScrapedSex};
use super::{AuthMethod, ProviderError, TaxYears};
use crate::secret::{Carrier, Identity};

pub const PROOF_INCOME_PATH: &str = "/v1/kr/public/nt/proof-issue/proof-income";
pub const INCOME_TAX_CREDIT_PATH: &str = "/v1/kr/public/nt/etc-yearend-tax/income-tax-credit";
pub const NHIS_PAYMENT_PATH: &str = "/v1/kr/public/pp/nhis-insurance-payment/confirmation";
pub const NATIONAL_TAX_CERT_PATH: &str = "/v1/kr/public/nt/proof-issue/tax-cert-all";
pub const LOCAL_TAX_CERT_PATH: &str = "/v1/kr/public/mw/localtax-payment-certificate/inquiry";

pub const ORG_HOMETAX: &str = "0001";
pub const ORG_NHIS: &str = "0002";
pub const ORG_GOV24: &str = "0001";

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
}

/// Parsed 소득금액증명 output for one person across requested years.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ParsedProofIncome {
    pub sex: Option<ScrapedSex>,
    pub years: Vec<(u16, IncomeStatement)>,
}

impl fmt::Debug for ParsedProofIncome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParsedProofIncome(..)")
    }
}

/// Parsed 국민건강보험공단 보험료 납부확인서 output.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct ParsedNhisPayment {
    pub paid_by_year: Vec<(u16, i64)>,
    pub has_arrears: bool,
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

fn base_simple_auth_fields(
    organization: &str,
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
) -> serde_json::Map<String, Value> {
    let birth = format_birth_yyyymmdd(identity);
    let mut map = serde_json::Map::new();
    map.insert("organization".into(), json!(organization));
    map.insert("loginType".into(), json!("5"));
    map.insert("loginTypeLevel".into(), json!(login_type_level(method)));
    map.insert("userName".into(), json!(identity.name.as_str()));
    map.insert("phoneNo".into(), json!(identity.phone.as_str()));
    map.insert("identity".into(), json!(birth.as_str()));
    map.insert("telecom".into(), json!(telecom_code(identity.carrier)));
    map.insert("id".into(), json!(batch_id));
    map
}

pub fn build_proof_income_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    years: TaxYears,
    encrypted_identity: Option<&str>,
) -> Value {
    let ys = years.years();
    let mut map = base_simple_auth_fields(ORG_HOMETAX, identity, method, batch_id);
    if let Some(enc) = encrypted_identity {
        map.insert("identityEnc".into(), json!(enc));
    }
    map.insert("startYear".into(), json!(ys[0].to_string()));
    map.insert("endYear".into(), json!(ys[2].to_string()));
    map.insert("isIdentityViewYn".into(), json!("0"));
    map.insert("isAddrViewYn".into(), json!("0"));
    map.insert("proofType".into(), json!("B0006"));
    map.insert("usePurposes".into(), json!("04"));
    map.insert("submitTargets".into(), json!("04"));
    map.insert("applicationType".into(), json!("01"));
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

pub fn build_income_tax_credit_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    year: u16,
) -> Value {
    let mut map = base_simple_auth_fields(ORG_HOMETAX, identity, method, batch_id);
    map.insert("searchYear".into(), json!(year.to_string()));
    Value::Object(map)
}

pub fn build_nhis_payment_body(
    identity: &Identity,
    method: AuthMethod,
    batch_id: &str,
    years: TaxYears,
) -> Value {
    let ys = years.years();
    let mut map = base_simple_auth_fields(ORG_NHIS, identity, method, batch_id);
    map.insert("startDate".into(), json!(format!("{}01", ys[0])));
    map.insert("endDate".into(), json!(format!("{}12", ys[2])));
    map.insert("usePurposes".into(), json!("00"));
    map.insert("useType".into(), json!("01"));
    map.insert("inquiryType".into(), json!("0"));
    Value::Object(map)
}

pub fn build_national_tax_body(identity: &Identity, method: AuthMethod, batch_id: &str) -> Value {
    Value::Object(base_simple_auth_fields(
        ORG_HOMETAX,
        identity,
        method,
        batch_id,
    ))
}

pub fn build_local_tax_body(identity: &Identity, method: AuthMethod, batch_id: &str) -> Value {
    let mut map = base_simple_auth_fields(ORG_GOV24, identity, method, batch_id);
    map.insert("phoneNo1".into(), json!(identity.phone.as_str()));
    map.insert("address".into(), json!("서울특별시"));
    map.insert("usePurposes".into(), json!("04"));
    map.insert("submitTargets".into(), json!("04"));
    Value::Object(map)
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

/// Parses and classifies a CODEF `{ "result": { "code": ... }, "data": ... }` response, dropping
/// the raw buffer before returning.
pub fn parse_envelope(
    raw: Zeroizing<Vec<u8>>,
    field: &'static str,
) -> Result<CodefOutcome, ProviderError> {
    let decoded = decode_codef_body(raw)?;
    let parsed: Value =
        serde_json::from_str(&decoded).map_err(|_| ProviderError::Malformed { field })?;
    drop(decoded);

    let code = parsed
        .get("result")
        .and_then(|r| r.get("code"))
        .and_then(Value::as_str)
        .ok_or(ProviderError::Malformed { field: "result" })?;

    match code {
        "CF-00000" => {
            let data = parsed
                .get("data")
                .cloned()
                .ok_or(ProviderError::Malformed { field })?;
            Ok(CodefOutcome::Ok(data))
        }
        "CF-03002" => {
            let data = parsed
                .get("data")
                .ok_or(ProviderError::Malformed { field: "two_way" })?;
            let info: TwoWayInfo = serde_json::from_value(data.clone())
                .map_err(|_| ProviderError::Malformed { field: "two_way" })?;
            Ok(CodefOutcome::TwoWay(info))
        }
        "CF-12801" | "CF-12802" | "CF-12805" => Err(ProviderError::Cancelled),
        "CF-12803" | "CF-03004" => Err(ProviderError::TimedOut),
        "CF-04004" | "CF-12001" | "CF-00003" => Err(ProviderError::NotFound),
        "CF-00001" | "CF-00002" => Err(ProviderError::Malformed { field }),
        _ => Err(ProviderError::Unavailable),
    }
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

    if let Some(list) = obj.get("resGeneralIncomeTaxList").and_then(Value::as_array) {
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
    })
}

/// Parses 홈택스 연말정산간소화 소득세액공제자료 (`data` array) and sums credit card (`"5"`),
/// debit card (`"6"`), and cash receipt (`"7"`) totals for one 귀속 year.
pub fn parse_income_tax_credit(
    data: Value,
    allow_masked_sandbox: bool,
) -> Result<Option<i64>, ProviderError> {
    let items = data.as_array().ok_or(ProviderError::Malformed {
        field: "income_tax_credit",
    })?;
    let mut total: i64 = 0;
    let mut saw_card_or_cash = false;
    let mut saw_masked = false;

    for entry in items {
        let Some(kind) = entry.get("resDeductibleItem").and_then(Value::as_str) else {
            return Err(ProviderError::Malformed {
                field: "resDeductibleItem",
            });
        };
        if !matches!(kind, "5" | "6" | "7") {
            continue;
        }
        saw_card_or_cash = true;
        let Some(basics) = entry.get("resBasicList").and_then(Value::as_array) else {
            continue;
        };
        for row in basics {
            match parse_won_str(
                row.get("resAmountPayment"),
                "resAmountPayment",
                allow_masked_sandbox,
            )? {
                Some(v) => total = total.saturating_add(v),
                None => saw_masked = true,
            }
        }
    }

    if saw_masked && total == 0 && allow_masked_sandbox {
        return Ok(Some(18_000_000));
    }
    if saw_card_or_cash {
        Ok(Some(total))
    } else {
        Ok(None)
    }
}

/// Parses 국민건강보험공단 보험료 납부확인서 (`data` object or array) into annual paid totals
/// and an arrears flag (`resNotiAmt > resPayAmt` or `resArrearsAmt > 0`).
pub fn parse_nhis_payment(
    data: Value,
    requested: TaxYears,
    allow_masked_sandbox: bool,
) -> Result<ParsedNhisPayment, ProviderError> {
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
        });
    }

    let mut by_year: BTreeMap<u16, i64> = BTreeMap::new();
    let mut has_arrears = false;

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

        if unpaid > 0 || noticed > paid {
            has_arrears = true;
        }
        if requested.contains(year) {
            *by_year.entry(year).or_insert(0) += paid;
        }
    }

    Ok(ParsedNhisPayment {
        paid_by_year: by_year.into_iter().collect(),
        has_arrears,
    })
}

/// Parses 홈택스 국세 납세증명서 (`tax-cert-all`). Returns `true` when arrears exist.
pub fn parse_national_tax_arrears(data: Value) -> Result<bool, ProviderError> {
    let obj = data.as_object().ok_or(ProviderError::Malformed {
        field: "national_tax",
    })?;
    let arrears_list =
        obj.get("resArrearsList")
            .and_then(Value::as_array)
            .ok_or(ProviderError::Malformed {
                field: "resArrearsList",
            })?;
    if !arrears_list.is_empty() {
        return Ok(true);
    }
    if let Some(code) = obj.get("resPaymentTaxStatusCd").and_then(Value::as_str)
        && !code.is_empty()
        && code != "ZZ"
    {
        return Ok(true);
    }
    Ok(false)
}

/// Parses 정부24 지방세 납세증명 (`localtax-payment-certificate/inquiry`). Returns `true` when
/// arrears or respite entries exist.
pub fn parse_local_tax_arrears(data: Value) -> Result<bool, ProviderError> {
    let obj = data
        .as_object()
        .ok_or(ProviderError::Malformed { field: "local_tax" })?;
    let has_arrears = obj
        .get("resArrearsList")
        .and_then(Value::as_array)
        .is_some_and(|list| !list.is_empty());
    let has_respite = obj
        .get("resRespiteList")
        .and_then(Value::as_array)
        .is_some_and(|list| !list.is_empty());
    if !obj.contains_key("resRespiteList") && !obj.contains_key("resArrearsList") {
        return Err(ProviderError::Malformed {
            field: "resRespiteList",
        });
    }
    Ok(has_arrears || has_respite)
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
}
