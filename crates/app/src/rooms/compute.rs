//! The seam between rooms and the engine. Rooms hold a partner's input only as opaque JSON and
//! hand both inputs to a `Compute`, so the engine's own types can be wired in without changing
//! how rooms seal, store, or delete anything.

use std::fmt;

use serde_json::{Value, json};

/// The largest input a submit accepts, in bytes of JSON.
pub const MAX_INPUT_BYTES: usize = 16 * 1024;

/// One partner's input. Its `Debug` prints no field, so an input cannot reach a log line.
#[derive(Clone, PartialEq)]
pub struct PartnerInput(Value);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InputError {
    #[error("the input is larger than {MAX_INPUT_BYTES} bytes")]
    TooLarge,
    #[error("the input is not a JSON object")]
    NotAnObject,
}

impl PartnerInput {
    pub fn from_json(value: Value) -> Result<Self, InputError> {
        if !value.is_object() {
            return Err(InputError::NotAnObject);
        }
        if serde_json::to_vec(&value).map_or(usize::MAX, |v| v.len()) > MAX_INPUT_BYTES {
            return Err(InputError::TooLarge);
        }
        Ok(Self(value))
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, InputError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(InputError::TooLarge);
        }
        serde_json::from_slice(bytes)
            .map_err(|_| InputError::NotAnObject)
            .and_then(Self::from_json)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.0).unwrap_or_default()
    }

    pub fn as_json(&self) -> &Value {
        &self.0
    }
}

impl fmt::Debug for PartnerInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PartnerInput(..)")
    }
}

/// What a room stores when it opens: each partner's private result and the shared report.
#[derive(Clone, PartialEq)]
pub struct Computed {
    pub private_a: Value,
    pub private_b: Value,
    pub shared: Value,
}

impl fmt::Debug for Computed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Computed(..)")
    }
}

/// Why the engine could not compute. The message must not quote an input value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the report could not be computed: {0}")]
pub struct ComputeError(pub String);

/// Computes both private results and the shared report from the two inputs. `a` is always
/// partner A's input, whichever partner submitted first.
pub trait Compute: Send + Sync {
    fn compute(&self, a: &PartnerInput, b: &PartnerInput) -> Result<Computed, ComputeError>;
}

/// Stands in for the engine until it is wired in. It stores a marker and nothing taken from
/// either input.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnginePending;

impl Compute for EnginePending {
    fn compute(&self, _a: &PartnerInput, _b: &PartnerInput) -> Result<Computed, ComputeError> {
        let pending = json!({ "engine": "pending" });
        Ok(Computed {
            private_a: pending.clone(),
            private_b: pending.clone(),
            shared: pending,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_must_be_a_small_object() {
        assert_eq!(
            PartnerInput::from_slice(b"[1]"),
            Err(InputError::NotAnObject)
        );
        assert_eq!(
            PartnerInput::from_slice(b"not json"),
            Err(InputError::NotAnObject)
        );
        let big = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_INPUT_BYTES));
        assert_eq!(
            PartnerInput::from_slice(big.as_bytes()),
            Err(InputError::TooLarge)
        );
        let ok = PartnerInput::from_slice(br#"{"net_assets": 1}"#).unwrap();
        assert_eq!(PartnerInput::from_slice(&ok.to_bytes()), Ok(ok.clone()));
        assert_eq!(format!("{ok:?}"), "PartnerInput(..)");
    }
}
