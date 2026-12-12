#![forbid(unsafe_code)]
//! The tier and synergy engine. Pure functions over `PartnerInput` and a
//! `PercentileTable`. No I/O: the crate depends on `serde` only.

mod band;
mod report;
mod table;
mod types;

pub use band::{MoneyBand, NARROWEST_MONEY_BAND, NARROWEST_NET_ASSET_TIER, PercentBand};
pub use report::{private_result, shared_report};
pub use table::{
    Attribution, Citation, Method, MissingSegment, PercentileTable, SegmentKey, TableError,
};
pub use types::{
    AllowanceToParents, BirthYear, InputError, MAX_AMOUNT, MonthlyWon, NetAssets, OtherTransfers,
    PartnerInput, PrivateResult, RentByTransfer, Sex, SharedReport, Tier, Won,
};
