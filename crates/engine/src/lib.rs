#![forbid(unsafe_code)]
//! The tier and synergy engine. Pure functions over `PartnerInput` or `VerifiedInput` and a
//! `PercentileTable`. No I/O: the crate depends on `serde` only.

mod band;
mod clean;
mod report;
mod table;
mod types;
mod years;

pub use band::{MoneyBand, NARROWEST_MONEY_BAND, NARROWEST_NET_ASSET_TIER, PercentBand};
pub use clean::{Arrears, Check, CheckKind, CleanPass, clean_pass};
pub use report::{
    ReportError, private_result, shared_report, verified_private_result, verified_report,
};
pub use table::{
    Attribution, Citation, Method, MissingSegment, PercentileTable, SegmentKey, TableError,
};
pub use types::{
    AllowanceToParents, AnnualWon, BirthYear, InputError, MAX_AMOUNT, MAX_YEARS, MonthlyWon,
    NetAssets, OtherTransfers, PartnerInput, PrivateResult, RentByTransfer, Sex, SharedReport,
    Tier, VerifiedInput, Won, YearFigures, Years,
};
pub use years::{ThreeYear, Trend, Variation};
