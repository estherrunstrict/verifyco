use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use enclave::{
    BoxFuture, Disclosures, PartnerToken, PinnedKey, ReportOutcome, ReportPayload, ReportToken,
    TokenError, UnixSeconds,
};
use engine::{MissingSegment, PercentileTable, PrivateResult, SharedReport};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::repo::RoomId;
use super::state::{BaseLevel, Partner, VerificationLevel};
use crate::enclave::{CombineInput, EnclaveClient, EnclaveError};

pub const MAX_INPUT_BYTES: usize = 16 * 1024;

pub const MAX_TOKEN_BYTES: usize = 16 * 1024;

pub const COMBINE_TIMEOUT: Duration = Duration::from_secs(5);

/// One partner's self-typed input behind a `Debug` that prints no field.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PartnerInput(engine::PartnerInput);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("the input is larger than {MAX_INPUT_BYTES} bytes")]
    TooLarge,
    #[error("the input is not a valid partner input")]
    Invalid,
}

impl PartnerInput {
    pub fn new(input: engine::PartnerInput) -> Self {
        Self(input)
    }

    pub fn from_json(value: serde_json::Value) -> Result<Self, InputError> {
        serde_json::from_value(value)
            .map(Self)
            .map_err(|_| InputError::Invalid)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, InputError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(InputError::TooLarge);
        }
        serde_json::from_slice(bytes)
            .map(Self)
            .map_err(|_| InputError::Invalid)
    }

    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(serde_json::to_vec(&self.0).unwrap_or_default())
    }

    pub fn engine(&self) -> &engine::PartnerInput {
        &self.0
    }
}

impl fmt::Debug for PartnerInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PartnerInput(..)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Submission {
    SelfTyped {
        level: VerificationLevel,
        input: PartnerInput,
    },
    Verified(PartnerToken),
}

impl Submission {
    pub fn self_typed(level: VerificationLevel, input: PartnerInput) -> Self {
        Self::SelfTyped { level, input }
    }

    pub fn verified(token: PartnerToken) -> Self {
        Self::Verified(token)
    }

    pub fn base_level(&self) -> BaseLevel {
        match self {
            Submission::SelfTyped { .. } => BaseLevel::SelfTyped,
            Submission::Verified(_) => BaseLevel::Verified,
        }
    }

    pub fn nominal_level(&self) -> VerificationLevel {
        match self {
            Submission::SelfTyped { level, .. } => level.clone(),
            Submission::Verified(_) => VerificationLevel::verified(BTreeSet::new()),
        }
    }

    pub(crate) fn to_seal_bytes(&self) -> Zeroizing<Vec<u8>> {
        match self {
            Submission::SelfTyped { input, .. } => input.to_bytes(),
            Submission::Verified(token) => Zeroizing::new(token.as_str().as_bytes().to_vec()),
        }
    }

    pub(crate) fn from_sealed_bytes(
        level: &VerificationLevel,
        bytes: &[u8],
    ) -> Result<Self, String> {
        match level.base {
            BaseLevel::SelfTyped => PartnerInput::from_slice(bytes)
                .map(|input| Submission::SelfTyped {
                    level: level.clone(),
                    input,
                })
                .map_err(|_| "the waiting input could not be read".into()),
            BaseLevel::Verified => {
                if bytes.len() > MAX_TOKEN_BYTES {
                    return Err("the waiting token exceeds size limit".into());
                }
                let raw = String::from_utf8(bytes.to_vec())
                    .map_err(|_| "the waiting token is not valid utf-8".to_owned())?;
                Ok(Submission::Verified(PartnerToken::from_wire(raw)))
            }
        }
    }
}

impl fmt::Debug for Submission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Submission::SelfTyped { .. } => f.write_str("Submission::SelfTyped(..)"),
            Submission::Verified(_) => f.write_str("Submission::Verified(..)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckContext {
    pub room_id: RoomId,
    pub partner: Partner,
    pub now: OffsetDateTime,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Computed {
    SelfTyped {
        private_a: PrivateResult,
        private_b: PrivateResult,
        shared: Box<SharedReport>,
    },
    Verified {
        private_a: PrivateResult,
        private_b: PrivateResult,
        report_token: ReportToken,
    },
}

impl fmt::Debug for Computed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Computed(..)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum Outcome {
    Open(Computed),
    Held {
        flagged: BTreeSet<Partner>,
        disclosed: Vec<Partner>,
        private_a: PrivateResult,
        private_b: PrivateResult,
    },
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Open(_) => f.write_str("Outcome::Open(..)"),
            Outcome::Held { .. } => f.write_str("Outcome::Held(..)"),
        }
    }
}

/// Why validation or computation failed. Never prints ages, birth years, or amounts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ComputeError {
    #[error("the percentile table has no segment for this partner")]
    NoSingleSegment,
    #[error("the percentile table has no segment for this couple")]
    NoCoupleSegment,
    #[error("the partner token is invalid or untrusted")]
    InvalidToken,
    #[error("the partner token has expired")]
    TokenExpired,
    #[error("the partner token belongs to another room")]
    TokenRoomMismatch,
    #[error("the partner token belongs to the other partner")]
    TokenPartnerMismatch,
    #[error("verified rooms are not enabled on this server")]
    EnclaveUnavailable,
    #[error("the enclave combine timed out")]
    TimedOut,
    #[error("the enclave rejected the request: {0}")]
    EnclaveRejected(String),
    #[error("the enclave could not be reached")]
    EnclaveTransport,
    #[error("the report could not be computed: {0}")]
    Other(&'static str),
}

impl From<MissingSegment> for ComputeError {
    fn from(missing: MissingSegment) -> Self {
        match missing {
            MissingSegment::Single { .. } => ComputeError::NoSingleSegment,
            MissingSegment::Couple { .. } => ComputeError::NoCoupleSegment,
        }
    }
}

pub trait Compute: Send + Sync {
    /// Validates a submission before it is sealed and returns its verified `VerificationLevel`.
    fn check(
        &self,
        submission: &Submission,
        ctx: &CheckContext,
    ) -> Result<VerificationLevel, ComputeError>;

    /// Combines partner A and partner B's submissions. `a` is always partner A's submission.
    fn compute<'a>(
        &'a self,
        a: &'a Submission,
        b: &'a Submission,
        disclosures: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>>;

    /// Pinned enclave verifying key, if verified rooms are enabled.
    fn verifying_key(&self) -> Option<&PinnedKey> {
        None
    }

    /// Refreshes an expired `Open` report token via the enclave.
    fn refresh<'a>(
        &'a self,
        _token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, ComputeError>> {
        Box::pin(async { Err(ComputeError::EnclaveUnavailable) })
    }

    fn refresh_verified<'a>(
        &'a self,
        token: &'a ReportToken,
        now: UnixSeconds,
    ) -> BoxFuture<'a, Result<(ReportToken, ReportPayload), ComputeError>> {
        Box::pin(async move {
            let refreshed = self.refresh(token).await?;
            let pinned = self
                .verifying_key()
                .ok_or(ComputeError::EnclaveUnavailable)?;
            let payload = refreshed
                .verify(pinned, now)
                .map_err(|_| ComputeError::InvalidToken)?;
            Ok((refreshed, payload))
        })
    }
}

pub struct EngineCompute {
    table: PercentileTable,
}

impl EngineCompute {
    pub fn new(table: PercentileTable) -> Self {
        Self { table }
    }

    pub fn from_file(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text)
            .map(Self::new)
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Compute for EngineCompute {
    fn check(
        &self,
        submission: &Submission,
        _ctx: &CheckContext,
    ) -> Result<VerificationLevel, ComputeError> {
        let Submission::SelfTyped { level, input } = submission else {
            return Err(ComputeError::EnclaveUnavailable);
        };
        engine::private_result(&input.0, &self.table)?;
        Ok(level.clone())
    }

    fn compute<'a>(
        &'a self,
        a: &'a Submission,
        b: &'a Submission,
        _disclosures: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>> {
        let res = match (a, b) {
            (Submission::SelfTyped { input: a, .. }, Submission::SelfTyped { input: b, .. }) => {
                (|| {
                    Ok(Outcome::Open(Computed::SelfTyped {
                        private_a: engine::private_result(&a.0, &self.table)?,
                        private_b: engine::private_result(&b.0, &self.table)?,
                        shared: Box::new(engine::shared_report_with_plan(&a.0, &b.0, &self.table)?),
                    }))
                })()
            }
            _ => Err(ComputeError::EnclaveUnavailable),
        };
        Box::pin(async move { res })
    }
}

pub struct EnclaveCompute {
    enclave: Arc<dyn EnclaveClient>,
}

impl EnclaveCompute {
    pub fn new(enclave: Arc<dyn EnclaveClient>) -> Self {
        Self { enclave }
    }
}

impl Compute for EnclaveCompute {
    fn check(
        &self,
        submission: &Submission,
        ctx: &CheckContext,
    ) -> Result<VerificationLevel, ComputeError> {
        let Submission::Verified(token) = submission else {
            return Err(ComputeError::Other(
                "enclave compute only handles verified tokens",
            ));
        };
        if token.as_str().len() > MAX_TOKEN_BYTES {
            return Err(ComputeError::InvalidToken);
        }
        let now = UnixSeconds(ctx.now.unix_timestamp());
        let header = token
            .verify_header(self.enclave.verifying_key(), now)
            .map_err(|err| match err {
                TokenError::Expired => ComputeError::TokenExpired,
                _ => ComputeError::InvalidToken,
            })?;
        let expected_room = enclave::RoomId::from_bytes(*ctx.room_id.0.as_bytes());
        if header.room_id != expected_room {
            return Err(ComputeError::TokenRoomMismatch);
        }
        if Partner::from_enclave(header.partner) != ctx.partner {
            return Err(ComputeError::TokenPartnerMismatch);
        }
        Ok(VerificationLevel::from_enclave(&header.level))
    }

    fn compute<'a>(
        &'a self,
        a: &'a Submission,
        b: &'a Submission,
        disclosures: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>> {
        Box::pin(async move {
            let (Submission::Verified(token_a), Submission::Verified(token_b)) = (a, b) else {
                return Err(ComputeError::Other(
                    "enclave compute requires two verified tokens",
                ));
            };
            let (out, payload) = self
                .enclave
                .combine_verified(&CombineInput {
                    token_a: token_a.clone(),
                    token_b: token_b.clone(),
                    disclosures,
                })
                .await
                .map_err(map_enclave_error)?;
            if out.held {
                if !matches!(payload.outcome, ReportOutcome::Held) {
                    return Err(ComputeError::Other(
                        "enclave returned open report token for held combine",
                    ));
                }
                let flagged: BTreeSet<Partner> =
                    out.flagged.into_iter().map(Partner::from_enclave).collect();
                let disclosed: Vec<Partner> = out
                    .disclosed
                    .into_iter()
                    .map(Partner::from_enclave)
                    .collect();
                let disclosed_set: BTreeSet<Partner> = disclosed.iter().copied().collect();
                if flagged.is_empty()
                    || !disclosed_set.is_subset(&flagged)
                    || disclosed_set.len() >= flagged.len()
                {
                    return Err(ComputeError::Other(
                        "enclave returned inconsistent held flags",
                    ));
                }
                Ok(Outcome::Held {
                    flagged,
                    disclosed,
                    private_a: out.private_a,
                    private_b: out.private_b,
                })
            } else {
                if !matches!(payload.outcome, ReportOutcome::Open { .. }) {
                    return Err(ComputeError::Other(
                        "enclave returned held report token for open combine",
                    ));
                }
                Ok(Outcome::Open(Computed::Verified {
                    private_a: out.private_a,
                    private_b: out.private_b,
                    report_token: out.report_token,
                }))
            }
        })
    }

    fn verifying_key(&self) -> Option<&PinnedKey> {
        Some(self.enclave.verifying_key())
    }

    fn refresh<'a>(
        &'a self,
        token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, ComputeError>> {
        Box::pin(async move { self.enclave.refresh(token).await.map_err(map_enclave_error) })
    }

    fn refresh_verified<'a>(
        &'a self,
        token: &'a ReportToken,
        now: UnixSeconds,
    ) -> BoxFuture<'a, Result<(ReportToken, ReportPayload), ComputeError>> {
        Box::pin(async move {
            self.enclave
                .refresh_verified(token, now)
                .await
                .map_err(map_enclave_error)
        })
    }
}

pub struct DispatchCompute {
    engine: Arc<dyn Compute>,
    enclave: Option<EnclaveCompute>,
}

impl DispatchCompute {
    pub fn new(engine: Arc<dyn Compute>, enclave: Option<Arc<dyn EnclaveClient>>) -> Self {
        Self {
            engine,
            enclave: enclave.map(EnclaveCompute::new),
        }
    }
}

impl Compute for DispatchCompute {
    fn check(
        &self,
        submission: &Submission,
        ctx: &CheckContext,
    ) -> Result<VerificationLevel, ComputeError> {
        match submission {
            Submission::SelfTyped { .. } => self.engine.check(submission, ctx),
            Submission::Verified(_) => self
                .enclave
                .as_ref()
                .ok_or(ComputeError::EnclaveUnavailable)?
                .check(submission, ctx),
        }
    }

    fn compute<'a>(
        &'a self,
        a: &'a Submission,
        b: &'a Submission,
        disclosures: Disclosures,
    ) -> BoxFuture<'a, Result<Outcome, ComputeError>> {
        match (a, b) {
            (Submission::SelfTyped { .. }, Submission::SelfTyped { .. }) => {
                self.engine.compute(a, b, disclosures)
            }
            (Submission::Verified(_), Submission::Verified(_)) => match &self.enclave {
                Some(enclave) => enclave.compute(a, b, disclosures),
                None => Box::pin(async { Err(ComputeError::EnclaveUnavailable) }),
            },
            _ => Box::pin(async { Err(ComputeError::Other("mismatched submission kinds")) }),
        }
    }

    fn verifying_key(&self) -> Option<&PinnedKey> {
        self.enclave.as_ref().and_then(Compute::verifying_key)
    }

    fn refresh<'a>(
        &'a self,
        token: &'a ReportToken,
    ) -> BoxFuture<'a, Result<ReportToken, ComputeError>> {
        match &self.enclave {
            Some(enclave) => enclave.refresh(token),
            None => Box::pin(async { Err(ComputeError::EnclaveUnavailable) }),
        }
    }

    fn refresh_verified<'a>(
        &'a self,
        token: &'a ReportToken,
        now: UnixSeconds,
    ) -> BoxFuture<'a, Result<(ReportToken, ReportPayload), ComputeError>> {
        match &self.enclave {
            Some(enclave) => enclave.refresh_verified(token, now),
            None => Box::pin(async { Err(ComputeError::EnclaveUnavailable) }),
        }
    }
}

fn map_enclave_error(err: EnclaveError) -> ComputeError {
    match err {
        EnclaveError::Token(TokenError::Expired) => ComputeError::TokenExpired,
        EnclaveError::Token(_) => ComputeError::InvalidToken,
        EnclaveError::Rejected { code, .. } => ComputeError::EnclaveRejected(code),
        EnclaveError::Transport => ComputeError::EnclaveTransport,
        _ => ComputeError::Other("enclave request failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INPUT: &str = r#"{"net_assets": 182000000, "take_home_monthly": 3400000,
        "spending_monthly": 1600000, "sex": "female", "birth_year": 1994,
        "allowance_to_parents": "under_300k", "rent_by_transfer": "500k_to_1m",
        "other_transfers": "none"}"#;

    #[test]
    fn input_round_trips_and_hides_its_fields() {
        let input = PartnerInput::from_slice(INPUT.as_bytes()).unwrap();
        assert_eq!(PartnerInput::from_slice(&input.to_bytes()), Ok(input));
        assert_eq!(format!("{input:?}"), "PartnerInput(..)");
    }

    #[test]
    fn a_bad_input_is_refused_without_quoting_it() {
        let out_of_range = INPUT.replace("182000000", "-9999999999999999");
        let err = PartnerInput::from_slice(out_of_range.as_bytes()).unwrap_err();
        assert_eq!(err, InputError::Invalid);
        assert!(!err.to_string().contains("9999"));
        assert_eq!(
            PartnerInput::from_slice(b"{\"net_assets\": 1}"),
            Err(InputError::Invalid)
        );
        let big = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_INPUT_BYTES));
        assert_eq!(
            PartnerInput::from_slice(big.as_bytes()),
            Err(InputError::TooLarge)
        );
    }

    #[test]
    fn a_missing_segment_names_no_age() {
        let err = ComputeError::from(MissingSegment::Couple {
            householder_age: 71,
            householder_birth_year: 1955,
            survey_year: 2026,
        });
        assert!(!err.to_string().contains("1955"));
        assert!(!err.to_string().contains("71"));
    }
}
