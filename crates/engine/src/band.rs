//! Every band edge lives here: tier floors, answer values, the per-partner flow bands,
//! and the bands the shared report shows.

use serde::{Deserialize, Serialize};

use crate::types::{
    AllowanceToParents, AnnualWon, NetAssets, OtherTransfers, PartnerInput, RentByTransfer, Tier,
    VerifiedInput, Won, YearFigures,
};
use crate::years::{Trend, Variation};

const MAN: i64 = 10_000;

/// The lowest percentile of each tier, highest tier first. PREMIER is the top 10%,
/// PRIME the next 20%, STABLE the next 30%, GROWTH the rest.
pub(crate) const TIER_FLOORS: [(Tier, u8); 3] =
    [(Tier::Premier, 90), (Tier::Prime, 70), (Tier::Stable, 40)];

pub(crate) fn tier_of(percentile: u8) -> Tier {
    TIER_FLOORS
        .iter()
        .find(|(_, floor)| percentile >= *floor)
        .map_or(Tier::Growth, |(tier, _)| *tier)
}

/// Per-partner bands for take-home pay and spending. Each partner's flows are rounded to
/// one of these bands before the two partners are combined. Bands: [0, 100만), [100만, 200만),
/// ... [900만, 1000만), [1000만, 1500만), [1500만, 2000만), [2000만, ∞).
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

/// Shared monthly savings bands: below 0, [0, 100만), [100만, 200만), [200만, 300만),
/// [300만, 500만), [500만, 700만), [700만, 1000만), 1000만 and above.
const SAVINGS_EDGES: [i64; 7] = [
    0,
    100 * MAN,
    200 * MAN,
    300 * MAN,
    500 * MAN,
    700 * MAN,
    1000 * MAN,
];

/// Shared savings-rate bands in whole percent: below 0, then 10-point bands up to 50, then 50 and above.
const RATE_EDGES_PERCENT: [i64; 6] = [0, 10, 20, 30, 40, 50];

const fn narrowest(edges: &[i64]) -> i64 {
    let mut min = i64::MAX;
    let mut i = 1;
    while i < edges.len() {
        let width = edges[i] - edges[i - 1];
        if width < min {
            min = width;
        }
        i += 1;
    }
    min
}

/// The narrowest bounded won band the shared report shows.
pub const NARROWEST_MONEY_BAND: Won = Won(narrowest(&SAVINGS_EDGES));

/// The narrowest bounded tier a couple segment may have. The shared report names the tier,
/// so a partner who knows their own net assets learns the other's within one tier width.
/// A table with a narrower STABLE or PRIME tier is refused when it is built or loaded.
pub const NARROWEST_NET_ASSET_TIER: Won = Won(10_000_000);

// The take-home bound holds by construction only while every per-partner flow band,
// including the bottom one [0, first edge), is at least as wide as the narrowest shared band.
const _: () = assert!(narrowest(&FLOW_EDGES) >= NARROWEST_MONEY_BAND.0);
const _: () = assert!(FLOW_EDGES[0] >= NARROWEST_MONEY_BAND.0);

/// Index of the band holding `x`: band k is [edges[k-1], edges[k]), with open ends.
fn band_index(edges: &[i64], x: i64) -> usize {
    edges.partition_point(|e| *e <= x)
}

fn band_bounds(edges: &[i64], k: usize) -> (Option<i64>, Option<i64>) {
    let from = k.checked_sub(1).map(|i| edges[i]);
    (from, edges.get(k).copied())
}

/// The value a per-partner flow counts at: the middle of its band, or the lower edge
/// of the open top band.
fn coarse_flow(x: Won) -> i64 {
    let k = band_index(&FLOW_EDGES, x.0);
    match band_bounds(&FLOW_EDGES, k) {
        (from, Some(to)) => (from.unwrap_or(0) + to) / 2,
        (Some(from), None) => from,
        (None, None) => unreachable!("FLOW_EDGES is not empty"),
    }
}

/// Answers count at the middle of their range. The open top range "400만 or more" counts at 450만.
pub(crate) fn allowance_value(a: AllowanceToParents) -> i64 {
    MAN * match a {
        AllowanceToParents::None => 0,
        AllowanceToParents::Under300k => 15,
        AllowanceToParents::From300kTo700k => 50,
        AllowanceToParents::From700kTo1500k => 110,
        AllowanceToParents::From1500k => 200,
        AllowanceToParents::From2500kTo4000k => 325,
        AllowanceToParents::From4000k => 450,
    }
}

fn rent_value(r: RentByTransfer) -> i64 {
    MAN * match r {
        RentByTransfer::None => 0,
        RentByTransfer::Under500k => 25,
        RentByTransfer::From500kTo1m => 75,
        RentByTransfer::From1mTo1500k => 125,
        RentByTransfer::From1500k => 200,
        RentByTransfer::From2500kTo4000k => 325,
        RentByTransfer::From4000k => 450,
    }
}

pub(crate) fn other_value(o: OtherTransfers) -> i64 {
    MAN * match o {
        OtherTransfers::None => 0,
        OtherTransfers::Under300k => 15,
        OtherTransfers::From300kTo700k => 50,
        OtherTransfers::From700kTo1500k => 110,
        OtherTransfers::From1500k => 200,
        OtherTransfers::From2500kTo4000k => 325,
        OtherTransfers::From4000k => 450,
    }
}

/// All that the synergy figures may see of a partner. Every field depends on a band or a
/// range answer, never on a raw amount, so any two inputs in the same bands give the same report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Coarse {
    pub(crate) take_home: i64,
    /// Spending, allowance to parents, and other transfers. Rent is kept apart.
    pub(crate) outflow: i64,
    pub(crate) rent: i64,
}

pub(crate) fn coarse(p: &PartnerInput) -> Coarse {
    Coarse {
        take_home: coarse_flow(p.take_home_monthly.won()),
        outflow: coarse_flow(p.spending_monthly.won())
            + allowance_value(p.allowance_to_parents)
            + other_value(p.other_transfers),
        rent: rent_value(p.rent_by_transfer),
    }
}

/// One verified year of a partner, seen as `coarse` sees a phase 0 month. The yearly amounts
/// become monthly by floor division by 12, which keeps every band edge exact: a yearly value
/// reaches the monthly edge `e` exactly when it reaches `12 * e`.
pub(crate) fn coarse_year(p: &VerifiedInput, y: &YearFigures) -> Coarse {
    let monthly = |x: AnnualWon| coarse_flow(Won(x.won().0 / 12));
    Coarse {
        take_home: monthly(y.take_home_annual()),
        outflow: monthly(y.spending_annual())
            + allowance_value(p.allowance_to_parents)
            + other_value(p.other_transfers),
        rent: rent_value(p.rent_by_transfer),
    }
}

/// A partner's net assets as the verified tier sees them: the middle of the
/// `NARROWEST_NET_ASSET_TIER` band that holds them. A partner who opens room after room with the
/// same other partner and retypes their own value learns the other's only to this band.
pub(crate) fn coarse_net_assets(n: NetAssets) -> i64 {
    let width = NARROWEST_NET_ASSET_TIER.0;
    n.won().0.div_euclid(width) * width + width / 2
}

// Year-to-year variation and trend edges, in whole percent. PROVISIONAL (Appendix F Q6). On
// 2026-12-12 we looked for a KOSIS 소득이동통계 table to set them. That survey reports moves
// between income quintiles and the share of people whose income rose or fell
// (mods.go.kr statDesc S004009, read 2026-12-12), not how far a household's yearly income
// swings around its mean, so no table supports these values. They stay at the brief's
// placeholders until the operator answers Q6.
/// Variation at or above this share of the mean is `Medium`.
pub(crate) const VARIATION_MEDIUM_PERCENT: i64 = 10;
/// Variation at or above this share of the mean is `Large`.
pub(crate) const VARIATION_LARGE_PERCENT: i64 = 25;
/// A change from the first to the last year of at least this share is `Rising` or `Falling`.
pub(crate) const TREND_PERCENT: i64 = 5;

/// `deviation / mean` as a word. Both in the same unit; `mean` > 0. An edge value takes the
/// larger word.
pub(crate) fn variation_of(deviation: i64, mean: i64) -> Variation {
    let at_least =
        |percent: i64| 100 * i128::from(deviation) >= i128::from(percent) * i128::from(mean);
    if at_least(VARIATION_LARGE_PERCENT) {
        Variation::Large
    } else if at_least(VARIATION_MEDIUM_PERCENT) {
        Variation::Medium
    } else {
        Variation::Small
    }
}

/// The change from `first` to `last` as a word. `first` > 0. A change of exactly
/// `TREND_PERCENT` counts as a move.
pub(crate) fn trend_of(first: i64, last: i64) -> Trend {
    let change = 100 * (i128::from(last) - i128::from(first));
    let edge = i128::from(TREND_PERCENT) * i128::from(first);
    if change >= edge {
        Trend::Rising
    } else if change <= -edge {
        Trend::Falling
    } else {
        Trend::Flat
    }
}

/// A half-open won band `[from, to)`. `None` is an open end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoneyBand {
    from: Option<Won>,
    to: Option<Won>,
}

impl MoneyBand {
    pub(crate) fn new(from: Option<Won>, to: Option<Won>) -> Self {
        Self { from, to }
    }

    pub fn from(&self) -> Option<Won> {
        self.from
    }

    pub fn to(&self) -> Option<Won> {
        self.to
    }
}

/// A half-open band of whole percent `[from_percent, to_percent)`. `None` is an open end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PercentBand {
    from_percent: Option<i64>,
    to_percent: Option<i64>,
}

impl PercentBand {
    pub fn from_percent(&self) -> Option<i64> {
        self.from_percent
    }

    pub fn to_percent(&self) -> Option<i64> {
        self.to_percent
    }
}

pub(crate) fn savings_band(savings: i64) -> MoneyBand {
    let (from, to) = band_bounds(&SAVINGS_EDGES, band_index(&SAVINGS_EDGES, savings));
    MoneyBand {
        from: from.map(Won),
        to: to.map(Won),
    }
}

/// `numerator / denominator` placed in a percent band without floats. `denominator` > 0.
pub(crate) fn rate_band(numerator: i64, denominator: i64) -> PercentBand {
    // x / d >= e / 100  <=>  100 * x >= e * d, for d > 0.
    let k = RATE_EDGES_PERCENT.partition_point(|e| {
        i128::from(*e) * i128::from(denominator) <= 100 * i128::from(numerator)
    });
    let (from_percent, to_percent) = band_bounds(&RATE_EDGES_PERCENT, k);
    PercentBand {
        from_percent,
        to_percent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_start_at_their_floor() {
        assert_eq!(tier_of(0), Tier::Growth);
        assert_eq!(tier_of(39), Tier::Growth);
        assert_eq!(tier_of(40), Tier::Stable);
        assert_eq!(tier_of(69), Tier::Stable);
        assert_eq!(tier_of(70), Tier::Prime);
        assert_eq!(tier_of(89), Tier::Prime);
        assert_eq!(tier_of(90), Tier::Premier);
        assert_eq!(tier_of(99), Tier::Premier);
    }

    #[test]
    fn flows_count_at_their_band_middle() {
        assert_eq!(coarse_flow(Won(0)), 50 * MAN);
        assert_eq!(coarse_flow(Won(999_999)), 50 * MAN);
        assert_eq!(coarse_flow(Won(1_000_000)), 150 * MAN);
        assert_eq!(coarse_flow(Won(12_000_000)), 1250 * MAN);
        assert_eq!(coarse_flow(Won(90_000_000)), 2000 * MAN);
    }

    #[test]
    fn rate_band_edges_are_exact() {
        assert_eq!(rate_band(1, 10).from_percent(), Some(10));
        assert_eq!(rate_band(999, 10_000).to_percent(), Some(10));
        assert_eq!(rate_band(-1, 10).to_percent(), Some(0));
        assert_eq!(rate_band(1, 2).from_percent(), Some(50));
        assert_eq!(rate_band(1, 2).to_percent(), None);
    }

    #[test]
    fn variation_edges_are_exact() {
        assert_eq!(variation_of(0, 1000), Variation::Small);
        assert_eq!(variation_of(99_999, 1_000_000), Variation::Small);
        assert_eq!(variation_of(100_000, 1_000_000), Variation::Medium);
        assert_eq!(variation_of(249_999, 1_000_000), Variation::Medium);
        assert_eq!(variation_of(250_000, 1_000_000), Variation::Large);
    }

    #[test]
    fn trend_edges_are_exact() {
        assert_eq!(trend_of(1_000_000, 1_050_000), Trend::Rising);
        assert_eq!(trend_of(1_000_000, 1_049_999), Trend::Flat);
        assert_eq!(trend_of(1_000_000, 950_001), Trend::Flat);
        assert_eq!(trend_of(1_000_000, 950_000), Trend::Falling);
    }

    #[test]
    fn yearly_flows_band_like_their_monthly_value() {
        let a = |won| AnnualWon::new("test", won).unwrap();
        let month = |won: i64| coarse_flow(Won(a(won).won().0 / 12));
        assert_eq!(month(11_999_999), 50 * MAN);
        assert_eq!(month(12_000_000), 150 * MAN);
    }

    #[test]
    fn net_assets_count_at_their_band_middle() {
        let n = |won| coarse_net_assets(NetAssets::new(won).unwrap());
        assert_eq!(n(0), 5_000_000);
        assert_eq!(n(9_999_999), 5_000_000);
        assert_eq!(n(10_000_000), 15_000_000);
        assert_eq!(n(-1), -5_000_000);
        assert_eq!(n(-10_000_000), -5_000_000);
        assert_eq!(n(-10_000_001), -15_000_000);
    }

    #[test]
    fn narrowest_money_band_is_one_million() {
        assert_eq!(NARROWEST_MONEY_BAND, Won(1_000_000));
    }
}
