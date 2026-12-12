use crate::band::{coarse, rate_band, savings_band};
use crate::table::{MissingSegment, PercentileTable, percentile_of, tier_in};
use crate::types::{PartnerInput, PrivateResult, SharedReport, Won};

/// The partner's percentile in their own single-person segment. Shown only to that partner.
pub fn private_result(
    input: &PartnerInput,
    table: &PercentileTable,
) -> Result<PrivateResult, MissingSegment> {
    let (segment, cutoffs) = table.single(input.sex, input.birth_year)?;
    let reached = percentile_of(cutoffs, input.net_assets.won());
    let percentile = reached - reached % table.method().private_step();
    Ok(PrivateResult {
        segment,
        percentile,
        top_percent: 100 - percentile,
        source: table.source_line(),
        method: table.method(),
        citation: table.citation(),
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
    })
}
