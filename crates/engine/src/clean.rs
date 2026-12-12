//! The Clean Pass: public-records arrears only (decision 7). Each check is clear, found, or not
//! taken. No amount and no date enters the engine.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::report::ReportError;

/// One Clean Pass check, in the order the report lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    /// 국세 체납
    NationalTax,
    /// 지방세 체납
    LocalTax,
    /// 건강보험료 체납
    HealthInsurance,
}

impl fmt::Display for CheckKind {
    /// The same name the JSON uses.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CheckKind::NationalTax => "national_tax",
            CheckKind::LocalTax => "local_tax",
            CheckKind::HealthInsurance => "health_insurance",
        })
    }
}

impl CheckKind {
    pub const ALL: [CheckKind; 3] = [
        CheckKind::NationalTax,
        CheckKind::LocalTax,
        CheckKind::HealthInsurance,
    ];
}

/// The outcome of one check for one partner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Clear,
    Found,
    NotChecked,
}

/// One partner's public-records arrears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arrears {
    pub national_tax: Check,
    pub local_tax: Check,
    pub health_insurance: Check,
}

impl Arrears {
    pub fn get(&self, kind: CheckKind) -> Check {
        match kind {
            CheckKind::NationalTax => self.national_tax,
            CheckKind::LocalTax => self.local_tax,
            CheckKind::HealthInsurance => self.health_insurance,
        }
    }

    /// The checks this partner took, in report order.
    pub fn checked(&self) -> Vec<CheckKind> {
        self.kinds(|c| c != Check::NotChecked)
    }

    /// The checks that found arrears. Shown only to this partner.
    pub fn failed(&self) -> Vec<CheckKind> {
        self.kinds(|c| c == Check::Found)
    }

    fn kinds(&self, keep: impl Fn(Check) -> bool) -> Vec<CheckKind> {
        CheckKind::ALL
            .into_iter()
            .filter(|k| keep(self.get(*k)))
            .collect()
    }
}

/// What both partners see: which checks were taken, and whether every one came back clear.
/// It never says which check failed or for whom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanPass {
    pub checked: Vec<CheckKind>,
    pub all_clear: bool,
}

/// The shared Clean Pass. Both partners must have taken the same checks (decision 6). `None`
/// when neither took any. A partner's failed checks reach only that partner, through
/// `Arrears::failed` in `verified_private_result`.
pub fn clean_pass(a: &Arrears, b: &Arrears) -> Result<Option<CleanPass>, ReportError> {
    let checked = a.checked();
    if checked != b.checked() {
        let differ = CheckKind::ALL
            .into_iter()
            .filter(|k| (a.get(*k) == Check::NotChecked) != (b.get(*k) == Check::NotChecked))
            .collect();
        return Err(ReportError::CheckSetsDiffer { differ });
    }
    if checked.is_empty() {
        return Ok(None);
    }
    let all_clear = a.failed().is_empty() && b.failed().is_empty();
    Ok(Some(CleanPass { checked, all_clear }))
}
