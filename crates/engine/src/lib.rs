#![forbid(unsafe_code)]
//! The tier and synergy engine. Pure functions over `PartnerInput` or `VerifiedInput` and a
//! `PercentileTable`. No I/O: the crate depends on `serde` only.

mod band;
mod clean;
mod plan;
mod report;
mod table;
mod types;
mod years;

pub use band::{MoneyBand, NARROWEST_MONEY_BAND, NARROWEST_NET_ASSET_TIER, PercentBand};
pub use clean::{Arrears, Check, CheckKind, CleanPass, clean_pass};
pub use plan::{
    AssetCapStatus, BEOTIMMOK_NET_ASSET_CAP_WON, DIDIMDOL_NET_ASSET_CAP_WON, FamilyCashflowSummary,
    LoanQualification, MARRIAGE_GIFT_TAX_FREE_COUPLE_WON, MARRIAGE_GIFT_TAX_FREE_SINGLE_WON,
    MIN_COMBINED_NET_ASSET_BAND, MarriagePlan, PolicyLoanCode, PolicyLoanTrack, StressDsrSummary,
    estimate_marriage_gift_tax_single, marriage_plan_from_report, self_typed_marriage_plan,
    verified_marriage_plan,
};
pub use report::{
    ReportError, private_result, shared_report, shared_report_with_plan, verified_private_result,
    verified_report,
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
