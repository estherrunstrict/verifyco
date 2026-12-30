use std::fmt;

use crate::band::{coarse, coarse_net_assets, rate_band, savings_band};
use crate::clean::{CheckKind, clean_pass};
use crate::table::{MissingSegment, PercentileTable, percentile_of, tier_in};
use crate::types::{
    BirthYear, InputError, MAX_YEARS, NetAssets, PartnerInput, PrivateResult, Sex, SharedReport,
    VerifiedInput, Won,
};
use crate::years::three_year;

/// The partner's percentile in their own single-person segment. Shown only to that partner.
pub fn private_result(
    input: &PartnerInput,
    table: &PercentileTable,
) -> Result<PrivateResult, MissingSegment> {
    percentile(input.net_assets, input.sex, input.birth_year, table)
}

/// A verified partner's own result: the percentile, plus the Clean Pass checks this partner
/// failed. It needs only this partner, so it can be computed before the other partner joins.
pub fn verified_private_result(
    input: &VerifiedInput,
    table: &PercentileTable,
) -> Result<PrivateResult, MissingSegment> {
    Ok(PrivateResult {
        failed_checks: input.arrears.failed(),
        ..percentile(input.net_assets, input.sex, input.birth_year, table)?
    })
}

fn percentile(
    net_assets: NetAssets,
    sex: Sex,
    birth_year: BirthYear,
    table: &PercentileTable,
) -> Result<PrivateResult, MissingSegment> {
    let (segment, cutoffs) = table.single(sex, birth_year)?;
    let reached = percentile_of(cutoffs, net_assets.won());
    let percentile = reached - reached % table.method().private_step();
    Ok(PrivateResult {
        segment,
        percentile,
        top_percent: 100 - percentile,
        source: table.source_line(),
        method: table.method(),
        citation: table.citation(),
        failed_checks: Vec::new(),
    })
}

/// The report both partners see. It is the same when `a` and `b` swap.
///
/// The tier uses the exact sum of net assets. The synergy figures see each partner only
/// through `band::coarse`, so they cannot narrow a partner's pay below one flow band.
/// Living together, the couple pays one rent, the larger of the two.
pub fn shared_report(
    a: &PartnerInput,
    b: &PartnerInput,
    table: &PercentileTable,
) -> Result<SharedReport, MissingSegment> {
    let (segment, cutoffs) = table.couple(a.birth_year, b.birth_year)?;
    let net = Won(a.net_assets.won().0 + b.net_assets.won().0);
    let (ca, cb) = (coarse(a), coarse(b));
    let take_home = ca.take_home + cb.take_home;
    let savings = take_home - ca.outflow - cb.outflow - ca.rent.max(cb.rent);
    Ok(SharedReport {
        segment,
        tier: tier_in(cutoffs, net),
        estimated_monthly_savings: savings_band(savings),
        // Each coarse take-home is at least the middle of the lowest flow band, so take_home > 0.
        estimated_savings_rate: rate_band(savings, take_home),
        source: table.source_line(),
        method: table.method(),
        citation: table.citation(),
        three_year: None,
        clean_pass: None,
        plan: None,
    })
}

/// Self-typed couple report bundled with its symmetric `MarriagePlan` (dense combined net-asset
/// band and fixed-transfer bands) so web rooms retain full plan precision after raw inputs drop.
pub fn shared_report_with_plan(
    a: &PartnerInput,
    b: &PartnerInput,
    table: &PercentileTable,
) -> Result<SharedReport, MissingSegment> {
    let mut report = shared_report(a, b, table)?;
    report.plan = Some(Box::new(crate::plan::self_typed_marriage_plan(
        a, b, table,
    )?));
    Ok(report)
}

/// The report both partners of a verified room see. It is the same when `a` and `b` swap.
///
/// The savings figures come from the three-year mean (decision 8). The tier sums each
/// partner's net assets rounded to the middle of a `NARROWEST_NET_ASSET_TIER` band, so typing a
/// new value room after room narrows the other partner only to that band. The Clean Pass shows
/// which checks were taken and whether all were clear, never who failed what.
pub fn verified_report(
    a: &VerifiedInput,
    b: &VerifiedInput,
    table: &PercentileTable,
) -> Result<SharedReport, ReportError> {
    let (segment, cutoffs) = table.couple(a.birth_year, b.birth_year)?;
    let clean_pass = clean_pass(&a.arrears, &b.arrears)?;
    let household = three_year(a, b)?;
    let net = Won(coarse_net_assets(a.net_assets) + coarse_net_assets(b.net_assets));
    Ok(SharedReport {
        segment,
        tier: tier_in(cutoffs, net),
        estimated_monthly_savings: household.three_year.average_savings,
        estimated_savings_rate: household.savings_rate,
        source: table.source_line(),
        method: table.method(),
        citation: table.citation(),
        three_year: Some(household.three_year),
        clean_pass,
        plan: None,
    })
}

/// Why a verified report cannot be made. No message names a partner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    MissingSegment(MissingSegment),
    /// The partners took different Clean Pass checks (decision 6). Names the checks that differ.
    CheckSetsDiffer {
        differ: Vec<CheckKind>,
    },
    /// The couple's years together do not fit the three-year window.
    Years(InputError),
}

impl From<MissingSegment> for ReportError {
    fn from(e: MissingSegment) -> Self {
        ReportError::MissingSegment(e)
    }
}

impl fmt::Display for ReportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReportError::MissingSegment(e) => e.fmt(f),
            ReportError::CheckSetsDiffer { differ } => {
                let names: Vec<_> = differ.iter().map(ToString::to_string).collect();
                write!(
                    f,
                    "arrears: the two partners took different checks ({}); both must take the same checks",
                    names.join(", ")
                )
            }
            // The message names no year, so it cannot tell one partner which years the other has.
            ReportError::Years(_) => write!(
                f,
                "years: together the partners' years cover more than {MAX_YEARS} consecutive years"
            ),
        }
    }
}

impl std::error::Error for ReportError {}
