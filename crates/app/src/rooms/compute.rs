//! The seam between rooms and the engine. A room hands both partners' inputs to a `Compute` and
//! stores only what it returns. `EngineCompute` is the real one; tests can pass their own.

use std::fmt;
use std::path::Path;

use engine::{MissingSegment, PercentileTable, PrivateResult, SharedReport};

/// The largest input a submit accepts, in bytes of JSON.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// One partner's input: the engine's `PartnerInput`, behind a `Debug` that prints no field, so
/// an input cannot reach a log line through this type.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PartnerInput(engine::PartnerInput);

/// Why an input was refused. It names no field value, because the message can reach the other
/// partner or a log.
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

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.0).unwrap_or_default()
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

/// What a room stores when it opens: each partner's private result and the shared report.
#[derive(Clone, PartialEq, Eq)]
pub struct Computed {
    pub private_a: PrivateResult,
    pub private_b: PrivateResult,
    pub shared: SharedReport,
}

impl fmt::Debug for Computed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Computed(..)")
    }
}

/// Why the results could not be computed. Like `InputError`, it names no age or birth year.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ComputeError {
    #[error("the percentile table has no segment for this partner")]
    NoSingleSegment,
    #[error("the percentile table has no segment for this couple")]
    NoCoupleSegment,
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
    /// Refuses an input that could never be computed, before it is sealed. The default accepts all.
    fn check(&self, _input: &PartnerInput) -> Result<(), ComputeError> {
        Ok(())
    }

    /// Both private results and the shared report. `a` is always partner A's input, whichever
    /// partner submitted first.
    fn compute(&self, a: &PartnerInput, b: &PartnerInput) -> Result<Computed, ComputeError>;
}

/// The engine over one percentile table.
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
    fn check(&self, input: &PartnerInput) -> Result<(), ComputeError> {
        engine::private_result(&input.0, &self.table)?;
        Ok(())
    }

    fn compute(&self, a: &PartnerInput, b: &PartnerInput) -> Result<Computed, ComputeError> {
        Ok(Computed {
            private_a: engine::private_result(&a.0, &self.table)?,
            private_b: engine::private_result(&b.0, &self.table)?,
            shared: engine::shared_report(&a.0, &b.0, &self.table)?,
        })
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
