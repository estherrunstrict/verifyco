use std::collections::BTreeSet;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, Payload};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::Signature;
use engine::{
    Arrears, Check, CheckKind, MarriagePlan, SharedReport, VerifiedInput, YearFigures, Years,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::keys::{EnclaveKeys, KeyId, KeyRing, PinnedKey, decode_hex, encode_hex};

pub const TOKEN_VERSION: u8 = 1;
const PARTNER_KIND: &str = "v1:partner";
const REPORT_KIND: &str = "v1:report";
const PARTNER_AAD_DOMAIN: &[u8] = b"verifyco:partner-body:v1\0";
const PARTNER_SIG_DOMAIN: &[u8] = b"verifyco:partner-token:v1\0";
const REPORT_SIG_DOMAIN: &[u8] = b"verifyco:report-token:v1\0";
const NONCE_BYTES: usize = 12;

/// Mirrors `engine::band::FLOW_EDGES` because `crates/engine` is untouched in P3.
/// Pinned by an exhaustive equivalence test in `crates/enclave/tests/token.rs`.
const MAN: i64 = 10_000;
const FLOW_EDGES: [i64; 12] = [
    100 * MAN,
    200 * MAN,
    300 * MAN,
    400 * MAN,
    500 * MAN,
    600 * MAN,
    700 * MAN,
    800 * MAN,
    900 * MAN,
    1000 * MAN,
    1500 * MAN,
    2000 * MAN,
];

fn coarse_monthly_midpoint(monthly_won: i64) -> i64 {
    let k = FLOW_EDGES.partition_point(|e| *e <= monthly_won);
    let from = k.checked_sub(1).map(|i| FLOW_EDGES[i]);
    let to = FLOW_EDGES.get(k).copied();
    match (from, to) {
        (from, Some(to)) => (from.unwrap_or(0) + to) / 2,
        (Some(from), None) => from,
        (None, None) => unreachable!("FLOW_EDGES is not empty"),
    }
}

/// Whole seconds since `UNIX_EPOCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixSeconds(pub i64);

impl UnixSeconds {
    pub fn now() -> Self {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Self(secs)
    }

    pub fn checked_add_secs(self, secs: i64) -> Option<Self> {
        self.0.checked_add(secs).map(Self)
    }
}

/// Validated lowercase hyphenated UUID (16 bytes).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomId([u8; 16]);

impl RoomId {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        rand::fill(&mut bytes);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn parse(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() != 36 || b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
            return None;
        }
        let mut compact = String::with_capacity(32);
        compact.push_str(&s[0..8]);
        compact.push_str(&s[9..13]);
        compact.push_str(&s[14..18]);
        compact.push_str(&s[19..23]);
        compact.push_str(&s[24..36]);
        decode_hex::<16>(&compact).map(Self)
    }

    pub fn to_hyphenated(self) -> String {
        let hex = encode_hex(&self.0);
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}

impl fmt::Display for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hyphenated())
    }
}

impl fmt::Debug for RoomId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hyphenated())
    }
}

impl Serialize for RoomId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hyphenated())
    }
}

impl<'de> Deserialize<'de> for RoomId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).ok_or_else(|| serde::de::Error::custom("invalid room_id"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Partner {
    A,
    B,
}

impl Partner {
    pub fn as_str(self) -> &'static str {
        match self {
            Partner::A => "a",
            Partner::B => "b",
        }
    }
}

impl fmt::Display for Partner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VerifiedBase {
    #[serde(rename = "VERIFIED")]
    Verified,
}

/// Optional verification modules on top of `VERIFIED`. Uninhabited in phase 1: health checkup and
/// marriage history stay out until their gates clear (decision 7, brief gates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum VerifiedModule {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedLevel {
    pub base: VerifiedBase,
    pub checks: BTreeSet<CheckKind>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub modules: BTreeSet<VerifiedModule>,
}

impl VerifiedLevel {
    pub fn all_checks() -> Self {
        Self {
            base: VerifiedBase::Verified,
            checks: CheckKind::ALL.into_iter().collect(),
            modules: BTreeSet::new(),
        }
    }

    pub fn with_checks(checks: impl IntoIterator<Item = CheckKind>) -> Self {
        Self {
            base: VerifiedBase::Verified,
            checks: checks.into_iter().collect(),
            modules: BTreeSet::new(),
        }
    }

    pub fn canonical_checks(&self) -> Vec<CheckKind> {
        CheckKind::ALL
            .into_iter()
            .filter(|k| self.checks.contains(k))
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisclosureChoice {
    Hold,
    Disclose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoarseError {
    MissingRequiredCheck(CheckKind),
    InvalidYear,
}

impl fmt::Display for CoarseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoarseError::MissingRequiredCheck(_) => f.write_str("missing_check"),
            CoarseError::InvalidYear => f.write_str("invalid_year"),
        }
    }
}

impl std::error::Error for CoarseError {}

/// A `VerifiedInput` whose yearly income and spending flows hold only `engine`'s monthly flow
/// band midpoints (×12) and whose arrears match the room's requested check set.
pub struct CoarseInput(VerifiedInput);

impl fmt::Debug for CoarseInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CoarseInput(..)")
    }
}

impl CoarseInput {
    pub fn from_verified(
        input: VerifiedInput,
        requested_checks: &BTreeSet<CheckKind>,
    ) -> Result<Self, CoarseError> {
        let resolve = |kind: CheckKind, actual: Check| -> Result<Check, CoarseError> {
            if requested_checks.contains(&kind) {
                match actual {
                    Check::Clear | Check::Found => Ok(actual),
                    Check::NotChecked => Err(CoarseError::MissingRequiredCheck(kind)),
                }
            } else {
                Ok(Check::NotChecked)
            }
        };

        let arrears = Arrears {
            national_tax: resolve(CheckKind::NationalTax, input.arrears.national_tax)?,
            local_tax: resolve(CheckKind::LocalTax, input.arrears.local_tax)?,
            health_insurance: resolve(CheckKind::HealthInsurance, input.arrears.health_insurance)?,
        };

        let mut coarse_years = Vec::with_capacity(input.years.as_slice().len());
        for y in input.years.as_slice() {
            let take_home = coarse_monthly_midpoint(y.take_home_annual().won().0 / 12) * 12;
            let spending = coarse_monthly_midpoint(y.spending_annual().won().0 / 12) * 12;
            coarse_years.push(
                YearFigures::new(i64::from(y.year()), take_home, spending)
                    .map_err(|_| CoarseError::InvalidYear)?,
            );
        }
        let years = Years::new(coarse_years).map_err(|_| CoarseError::InvalidYear)?;

        Ok(Self(VerifiedInput {
            years,
            net_assets: input.net_assets,
            sex: input.sex,
            birth_year: input.birth_year,
            allowance_to_parents: input.allowance_to_parents,
            rent_by_transfer: input.rent_by_transfer,
            other_transfers: input.other_transfers,
            arrears,
        }))
    }

    pub fn as_verified(&self) -> &VerifiedInput {
        &self.0
    }

    pub fn years_used(&self) -> u8 {
        self.0.years.as_slice().len() as u8
    }

    pub(crate) fn from_sealed_verified(
        input: VerifiedInput,
        expected_checks: &BTreeSet<CheckKind>,
    ) -> Result<Self, TokenError> {
        let actual: BTreeSet<CheckKind> = input.arrears.checked().into_iter().collect();
        if actual != *expected_checks {
            return Err(TokenError::CheckMismatch);
        }
        for y in input.years.as_slice() {
            let expected_th = coarse_monthly_midpoint(y.take_home_annual().won().0 / 12) * 12;
            let expected_sp = coarse_monthly_midpoint(y.spending_annual().won().0 / 12) * 12;
            if y.take_home_annual().won().0 != expected_th
                || y.spending_annual().won().0 != expected_sp
            {
                return Err(TokenError::Malformed);
            }
        }
        Ok(Self(input))
    }
}

/// Readable header of a `PartnerToken`. Carries `years_used` and the checks taken, never outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartnerHeader {
    pub version: u8,
    pub room_id: RoomId,
    pub partner: Partner,
    pub level: VerifiedLevel,
    pub years_used: u8,
    pub issued_at: UnixSeconds,
    pub expires_at: UnixSeconds,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartnerBodyWire {
    input: VerifiedInput,
    disclosure: DisclosureChoice,
}

#[derive(Serialize)]
struct PartnerBodyRef<'a> {
    input: &'a VerifiedInput,
    disclosure: DisclosureChoice,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartnerEnvelopeWire {
    k: String,
    kid: KeyId,
    h: String,
    n: String,
    c: String,
    s: String,
}

pub struct OpenedPartnerToken {
    pub key_id: KeyId,
    pub header: PartnerHeader,
    pub input: CoarseInput,
    pub disclosure: DisclosureChoice,
}

impl fmt::Debug for OpenedPartnerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpenedPartnerToken(..)")
    }
}

/// Base64url JSON `PartnerToken` (non-JWT).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PartnerToken(String);

impl fmt::Debug for PartnerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PartnerToken(..)")
    }
}

impl PartnerToken {
    pub fn from_wire(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn seal(
        keys: &EnclaveKeys,
        header: &PartnerHeader,
        input: &CoarseInput,
        disclosure: DisclosureChoice,
    ) -> Result<Self, TokenError> {
        if header.version != TOKEN_VERSION
            || header.years_used != input.years_used()
            || header.issued_at >= header.expires_at
        {
            return Err(TokenError::Malformed);
        }
        let actual_checks: BTreeSet<CheckKind> =
            input.as_verified().arrears.checked().into_iter().collect();
        if actual_checks != header.level.checks {
            return Err(TokenError::CheckMismatch);
        }

        let h_bytes = serde_json::to_vec(header).map_err(|_| TokenError::Malformed)?;
        let body = PartnerBodyRef {
            input: input.as_verified(),
            disclosure,
        };
        let plaintext =
            Zeroizing::new(serde_json::to_vec(&body).map_err(|_| TokenError::Malformed)?);
        let mut nonce = [0u8; NONCE_BYTES];
        rand::fill(&mut nonce);
        let aad = build_partner_aad(keys.key_id(), &h_bytes);
        let ciphertext = keys
            .cipher()
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: &plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| TokenError::Malformed)?;
        drop(plaintext);

        let preimage = build_partner_sig_preimage(keys.key_id(), &h_bytes, &nonce, &ciphertext);
        let sig = keys.sign(&preimage);
        let envelope = PartnerEnvelopeWire {
            k: PARTNER_KIND.to_owned(),
            kid: keys.key_id(),
            h: URL_SAFE_NO_PAD.encode(&h_bytes),
            n: URL_SAFE_NO_PAD.encode(nonce),
            c: URL_SAFE_NO_PAD.encode(&ciphertext),
            s: URL_SAFE_NO_PAD.encode(sig),
        };
        let json = serde_json::to_vec(&envelope).map_err(|_| TokenError::Malformed)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(json)))
    }

    /// Verifies `kid`, Ed25519 signature over raw bytes before parsing `PartnerHeader`, and expiry.
    pub fn verify_header(
        &self,
        pinned: &PinnedKey,
        now: UnixSeconds,
    ) -> Result<PartnerHeader, TokenError> {
        let decoded = self.decode_envelope()?;
        if decoded.kid != pinned.key_id() {
            return Err(TokenError::UnknownKey);
        }
        let preimage = build_partner_sig_preimage(
            decoded.kid,
            &decoded.h_bytes,
            &decoded.nonce,
            &decoded.c_bytes,
        );
        pinned
            .verifying_key()
            .verify_strict(&preimage, &decoded.signature)
            .map_err(|_| TokenError::InvalidSignature)?;
        let header: PartnerHeader =
            serde_json::from_slice(&decoded.h_bytes).map_err(|_| TokenError::Malformed)?;
        if header.version != TOKEN_VERSION || header.issued_at >= header.expires_at {
            return Err(TokenError::Malformed);
        }
        if now >= header.expires_at {
            return Err(TokenError::Expired);
        }
        Ok(header)
    }

    /// Enclave-side open: checks `kid` in `ring`, verifies Ed25519 signature before parsing JSON,
    /// decrypts AES-256-GCM with raw `h_bytes` AAD into a `Zeroizing` buffer, and validates expiry
    /// and check consistency.
    pub fn open(&self, ring: &KeyRing, now: UnixSeconds) -> Result<OpenedPartnerToken, TokenError> {
        let decoded = self.decode_envelope()?;
        let keys = ring.get(decoded.kid).ok_or(TokenError::UnknownKey)?;
        let preimage = build_partner_sig_preimage(
            decoded.kid,
            &decoded.h_bytes,
            &decoded.nonce,
            &decoded.c_bytes,
        );
        keys.verifying_key()
            .verify_strict(&preimage, &decoded.signature)
            .map_err(|_| TokenError::InvalidSignature)?;
        let aad = build_partner_aad(decoded.kid, &decoded.h_bytes);
        let plaintext = Zeroizing::new(
            keys.cipher()
                .decrypt(
                    &decoded.nonce.into(),
                    Payload {
                        msg: &decoded.c_bytes,
                        aad: &aad,
                    },
                )
                .map_err(|_| TokenError::DecryptFailed)?,
        );
        let header: PartnerHeader =
            serde_json::from_slice(&decoded.h_bytes).map_err(|_| TokenError::Malformed)?;
        if header.version != TOKEN_VERSION || header.issued_at >= header.expires_at {
            return Err(TokenError::Malformed);
        }
        if now >= header.expires_at {
            return Err(TokenError::Expired);
        }
        let body: PartnerBodyWire =
            serde_json::from_slice(&plaintext).map_err(|_| TokenError::Malformed)?;
        drop(plaintext);
        let input = CoarseInput::from_sealed_verified(body.input, &header.level.checks)?;
        if input.years_used() != header.years_used {
            return Err(TokenError::Malformed);
        }
        Ok(OpenedPartnerToken {
            key_id: decoded.kid,
            header,
            input,
            disclosure: body.disclosure,
        })
    }

    fn decode_envelope(&self) -> Result<DecodedPartnerEnvelope, TokenError> {
        let outer = URL_SAFE_NO_PAD
            .decode(self.0.as_bytes())
            .map_err(|_| TokenError::Malformed)?;
        let wire: PartnerEnvelopeWire =
            serde_json::from_slice(&outer).map_err(|_| TokenError::Malformed)?;
        if wire.k != PARTNER_KIND {
            return Err(TokenError::WrongKind);
        }
        let h_bytes = URL_SAFE_NO_PAD
            .decode(wire.h.as_bytes())
            .map_err(|_| TokenError::Malformed)?;
        let nonce = decode_nonce(&wire.n)?;
        let c_bytes = URL_SAFE_NO_PAD
            .decode(wire.c.as_bytes())
            .map_err(|_| TokenError::Malformed)?;
        let sig_bytes = decode_signature(&wire.s)?;
        Ok(DecodedPartnerEnvelope {
            kid: wire.kid,
            h_bytes,
            nonce,
            c_bytes,
            signature: Signature::from_bytes(&sig_bytes),
        })
    }
}

struct DecodedPartnerEnvelope {
    kid: KeyId,
    h_bytes: Vec<u8>,
    nonce: [u8; NONCE_BYTES],
    c_bytes: Vec<u8>,
    signature: Signature,
}

/// Outcome inside a `ReportToken`. Holds zero per-partner fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ReportOutcome {
    Open {
        report: Box<SharedReport>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        disclosed_checks: Vec<CheckKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        plan: Option<Box<MarriagePlan>>,
    },
    Held,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportPayload {
    pub version: u8,
    pub room_id: RoomId,
    pub level: VerifiedLevel,
    pub outcome: ReportOutcome,
    pub issued_at: UnixSeconds,
    pub expires_at: UnixSeconds,
}

impl ReportPayload {
    pub fn is_held(&self) -> bool {
        matches!(self.outcome, ReportOutcome::Held)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportEnvelopeWire {
    k: String,
    kid: KeyId,
    p: String,
    s: String,
}

/// Base64url JSON `ReportToken` (non-JWT).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReportToken(String);

impl fmt::Debug for ReportToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReportToken(..)")
    }
}

impl ReportToken {
    pub fn from_wire(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn sign(keys: &EnclaveKeys, payload: &ReportPayload) -> Result<Self, TokenError> {
        if payload.version != TOKEN_VERSION || payload.issued_at >= payload.expires_at {
            return Err(TokenError::Malformed);
        }
        let p_bytes = serde_json::to_vec(payload).map_err(|_| TokenError::Malformed)?;
        let preimage = build_report_sig_preimage(keys.key_id(), &p_bytes);
        let sig = keys.sign(&preimage);
        let envelope = ReportEnvelopeWire {
            k: REPORT_KIND.to_owned(),
            kid: keys.key_id(),
            p: URL_SAFE_NO_PAD.encode(&p_bytes),
            s: URL_SAFE_NO_PAD.encode(sig),
        };
        let json = serde_json::to_vec(&envelope).map_err(|_| TokenError::Malformed)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(json)))
    }

    pub fn verify(
        &self,
        pinned: &PinnedKey,
        now: UnixSeconds,
    ) -> Result<ReportPayload, TokenError> {
        let decoded = self.decode_envelope()?;
        if decoded.kid != pinned.key_id() {
            return Err(TokenError::UnknownKey);
        }
        let preimage = build_report_sig_preimage(decoded.kid, &decoded.p_bytes);
        pinned
            .verifying_key()
            .verify_strict(&preimage, &decoded.signature)
            .map_err(|_| TokenError::InvalidSignature)?;
        let payload: ReportPayload =
            serde_json::from_slice(&decoded.p_bytes).map_err(|_| TokenError::Malformed)?;
        if payload.version != TOKEN_VERSION || payload.issued_at >= payload.expires_at {
            return Err(TokenError::Malformed);
        }
        if now >= payload.expires_at {
            return Err(TokenError::Expired);
        }
        Ok(payload)
    }

    /// Verifies `kid` and Ed25519 signature ignoring expiry (used by `refresh`).
    pub fn verify_for_refresh(&self, ring: &KeyRing) -> Result<ReportPayload, TokenError> {
        let decoded = self.decode_envelope()?;
        let keys = ring.get(decoded.kid).ok_or(TokenError::UnknownKey)?;
        let preimage = build_report_sig_preimage(decoded.kid, &decoded.p_bytes);
        keys.verifying_key()
            .verify_strict(&preimage, &decoded.signature)
            .map_err(|_| TokenError::InvalidSignature)?;
        let payload: ReportPayload =
            serde_json::from_slice(&decoded.p_bytes).map_err(|_| TokenError::Malformed)?;
        if payload.version != TOKEN_VERSION || payload.issued_at >= payload.expires_at {
            return Err(TokenError::Malformed);
        }
        Ok(payload)
    }

    fn decode_envelope(&self) -> Result<DecodedReportEnvelope, TokenError> {
        let outer = URL_SAFE_NO_PAD
            .decode(self.0.as_bytes())
            .map_err(|_| TokenError::Malformed)?;
        let wire: ReportEnvelopeWire =
            serde_json::from_slice(&outer).map_err(|_| TokenError::Malformed)?;
        if wire.k != REPORT_KIND {
            return Err(TokenError::WrongKind);
        }
        let p_bytes = URL_SAFE_NO_PAD
            .decode(wire.p.as_bytes())
            .map_err(|_| TokenError::Malformed)?;
        let sig_bytes = decode_signature(&wire.s)?;
        Ok(DecodedReportEnvelope {
            kid: wire.kid,
            p_bytes,
            signature: Signature::from_bytes(&sig_bytes),
        })
    }
}

struct DecodedReportEnvelope {
    kid: KeyId,
    p_bytes: Vec<u8>,
    signature: Signature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenError {
    Malformed,
    WrongKind,
    UnknownKey,
    InvalidSignature,
    DecryptFailed,
    Expired,
    CheckMismatch,
}

impl TokenError {
    pub fn code(self) -> &'static str {
        match self {
            TokenError::Malformed | TokenError::WrongKind => "invalid_token",
            TokenError::UnknownKey => "unknown_key",
            TokenError::InvalidSignature => "invalid_signature",
            TokenError::DecryptFailed => "invalid_ciphertext",
            TokenError::Expired => "token_expired",
            TokenError::CheckMismatch => "level_mismatch",
        }
    }
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for TokenError {}

fn decode_nonce(encoded: &str) -> Result<[u8; NONCE_BYTES], TokenError> {
    if encoded.len() != 16 {
        return Err(TokenError::Malformed);
    }
    let mut buf = [0u8; NONCE_BYTES];
    let n = URL_SAFE_NO_PAD
        .decode_slice(encoded.as_bytes(), &mut buf)
        .map_err(|_| TokenError::Malformed)?;
    if n != NONCE_BYTES {
        return Err(TokenError::Malformed);
    }
    Ok(buf)
}

fn decode_signature(encoded: &str) -> Result<[u8; 64], TokenError> {
    if encoded.len() != 86 {
        return Err(TokenError::Malformed);
    }
    let mut buf = [0u8; 66];
    let n = URL_SAFE_NO_PAD
        .decode_slice(encoded.as_bytes(), &mut buf)
        .map_err(|_| TokenError::Malformed)?;
    if n != 64 {
        return Err(TokenError::Malformed);
    }
    Ok(buf[..64].try_into().expect("64 bytes checked"))
}

pub(crate) fn scrub_coarse_input(input: CoarseInput) {
    let mut years: Vec<YearFigures> = input.0.years.into();
    if let Ok(blank) = YearFigures::new(1900, 0, 0) {
        years.fill(blank);
        std::hint::black_box(&mut years);
    }
}

fn build_partner_aad(kid: KeyId, h_bytes: &[u8]) -> Vec<u8> {
    let mut aad = Vec::with_capacity(PARTNER_AAD_DOMAIN.len() + 8 + 4 + h_bytes.len());
    aad.extend_from_slice(PARTNER_AAD_DOMAIN);
    aad.extend_from_slice(kid.as_bytes());
    aad.extend_from_slice(&(h_bytes.len() as u32).to_be_bytes());
    aad.extend_from_slice(h_bytes);
    aad
}

fn build_partner_sig_preimage(
    kid: KeyId,
    h_bytes: &[u8],
    nonce: &[u8; NONCE_BYTES],
    c_bytes: &[u8],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(
        PARTNER_SIG_DOMAIN.len() + 8 + 4 + h_bytes.len() + NONCE_BYTES + 4 + c_bytes.len(),
    );
    buf.extend_from_slice(PARTNER_SIG_DOMAIN);
    buf.extend_from_slice(kid.as_bytes());
    buf.extend_from_slice(&(h_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(h_bytes);
    buf.extend_from_slice(nonce);
    buf.extend_from_slice(&(c_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(c_bytes);
    buf
}

fn build_report_sig_preimage(kid: KeyId, p_bytes: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(REPORT_SIG_DOMAIN.len() + 8 + 4 + p_bytes.len());
    buf.extend_from_slice(REPORT_SIG_DOMAIN);
    buf.extend_from_slice(kid.as_bytes());
    buf.extend_from_slice(&(p_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(p_bytes);
    buf
}
