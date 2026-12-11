//! The reverse-calculation property: a partner who knows their own input and the shared
//! report cannot narrow the other partner's net assets below one tier width, or their
//! take-home pay or spending below the narrowest band.
//!
//! For each generated couple the test fixes A and the report, then searches B inputs that
//! give the same report. It varies one field of B at a time and keeps the others at B's
//! true values. That finds a subset of all matching B inputs, and a subset never has a
//! wider span than the full set, so a pass here implies a pass for the full set. The span
//! counts only points where `shared_report` was run and returned the same report.
//!
//! Run with `--no-capture` to see the seed and counts. Set `NO_INVERSION_SEED` to reproduce a run.

use std::time::Instant;

use engine::{
    AllowanceToParents, BirthYear, MonthlyWon, NARROWEST_MONEY_BAND, NetAssets, OtherTransfers,
    PartnerInput, PercentileTable, RentByTransfer, Sex, SharedReport, Tier, shared_report,
};

const TABLE: &str = include_str!("../../../fixtures/mdis/synthetic-table.json");
/// The published-scaled table built from KOSIS figures. Its age bands also cover 1952 to 2006.
const KOSIS_TABLE: &str = include_str!("../../../tables/kosis-2026.json");
const COUPLES: usize = 10_000;
const DEFAULT_SEED: u64 = 0x5EED_2026_1211;

// The generator's ranges. Birth years cover every age band in the synthetic table.
const NET_MIN: i64 = -200_000_000;
const NET_MAX: i64 = 3_000_000_000;
const TAKE_HOME_MAX: i64 = 15_000_000;
const SPENDING_MAX: i64 = 10_000_000;
const BIRTH_MIN: i64 = 1952;
const BIRTH_MAX: i64 = 2006;

/// SplitMix64. Small, fixed, and enough for a test generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

fn partner(rng: &mut Rng) -> PartnerInput {
    let net = match rng.below(10) {
        0 => rng.range(NET_MIN, -1),
        1..=3 => rng.range(0, 100_000_000),
        4..=7 => rng.range(100_000_000, 1_000_000_000),
        _ => rng.range(1_000_000_000, NET_MAX),
    };
    let take_home = match rng.below(10) {
        0 => 0,
        1..=7 => rng.range(1_500_000, 7_000_000),
        _ => rng.range(0, TAKE_HOME_MAX),
    };
    PartnerInput {
        net_assets: NetAssets::new(net).unwrap(),
        take_home_monthly: MonthlyWon::new(take_home).unwrap(),
        spending_monthly: MonthlyWon::new(rng.range(0, SPENDING_MAX)).unwrap(),
        sex: rng.pick(&[Sex::Female, Sex::Male]),
        birth_year: BirthYear::new(rng.range(BIRTH_MIN, BIRTH_MAX)).unwrap(),
        allowance_to_parents: rng.pick(&[
            AllowanceToParents::None,
            AllowanceToParents::Under300k,
            AllowanceToParents::From300kTo700k,
            AllowanceToParents::From700kTo1500k,
            AllowanceToParents::From1500k,
        ]),
        rent_by_transfer: rng.pick(&[
            RentByTransfer::None,
            RentByTransfer::Under500k,
            RentByTransfer::From500kTo1m,
            RentByTransfer::From1mTo1500k,
            RentByTransfer::From1500k,
        ]),
        other_transfers: rng.pick(&[
            OtherTransfers::None,
            OtherTransfers::Under300k,
            OtherTransfers::From300kTo700k,
            OtherTransfers::From700kTo1500k,
            OtherTransfers::From1500k,
        ]),
    }
}

fn seed() -> u64 {
    match std::env::var("NO_INVERSION_SEED") {
        Ok(s) => s
            .strip_prefix("0x")
            .map_or_else(|| s.parse(), |hex| u64::from_str_radix(hex, 16))
            .expect("NO_INVERSION_SEED is a u64"),
        Err(_) => DEFAULT_SEED,
    }
}

fn couples(seed: u64, n: usize) -> Vec<(PartnerInput, PartnerInput)> {
    let mut rng = Rng(seed);
    (0..n)
        .map(|_| (partner(&mut rng), partner(&mut rng)))
        .collect()
}

/// The farthest value from `truth` toward `limit` that `same` confirmed, found by
/// doubling the step and then bisecting to one won.
fn reach(truth: i64, limit: i64, same: &impl Fn(i64) -> bool) -> i64 {
    let dir = if limit >= truth { 1 } else { -1 };
    let mut good = truth;
    let mut step: i64 = 1_000;
    while good != limit {
        let probe = if dir > 0 {
            good.saturating_add(step).min(limit)
        } else {
            good.saturating_sub(step).max(limit)
        };
        if same(probe) {
            good = probe;
            step = step.saturating_mul(2);
            continue;
        }
        let mut bad = probe;
        while (bad - good).abs() > 1 {
            let mid = good + (bad - good) / 2;
            if same(mid) {
                good = mid;
            } else {
                bad = mid;
            }
        }
        break;
    }
    good
}

/// Inclusive won span of the confirmed matching values around `truth`.
fn span(truth: i64, min: i64, max: i64, same: impl Fn(i64) -> bool) -> i64 {
    reach(truth, max, &same) - reach(truth, min, &same) + 1
}

struct Widths {
    /// The widest bounded tier over all couple segments. The net-asset search reaches this
    /// far past the generator's range, so the range edge never cuts a tier short.
    margin: i64,
}

fn tier_width(t: &PercentileTable, a: BirthYear, b: BirthYear, tier: Tier) -> Option<i64> {
    match t.tier_bounds(a, b, tier).unwrap() {
        (Some(lo), Some(hi)) => Some(hi.0 - lo.0),
        _ => None,
    }
}

fn widths(t: &PercentileTable) -> Widths {
    let margin = (BIRTH_MIN..=BIRTH_MAX)
        .flat_map(|y| {
            let y = BirthYear::new(y).unwrap();
            [Tier::Stable, Tier::Prime]
                .into_iter()
                .filter_map(move |tier| tier_width(t, y, y, tier))
        })
        .max()
        .unwrap();
    Widths { margin }
}

/// One tier width for this couple: the reported tier's width, or, for an open tier,
/// the widest bounded tier in the couple's segment.
fn wanted_net_span(t: &PercentileTable, a: &PartnerInput, b: &PartnerInput, tier: Tier) -> i64 {
    tier_width(t, a.birth_year, b.birth_year, tier).unwrap_or_else(|| {
        [Tier::Stable, Tier::Prime]
            .into_iter()
            .filter_map(|tier| tier_width(t, a.birth_year, b.birth_year, tier))
            .max()
            .unwrap()
    })
}

struct Found {
    net_span: i64,
    net_wanted: i64,
    take_home_span: i64,
    spending_span: i64,
}

fn check<R: PartialEq>(
    oracle: &impl Fn(&PartnerInput, &PartnerInput) -> R,
    t: &PercentileTable,
    w: &Widths,
    a: &PartnerInput,
    b: &PartnerInput,
) -> Result<Found, String> {
    let report = oracle(a, b);
    let tier = shared_report(a, b, t).unwrap().tier;
    let net_wanted = wanted_net_span(t, a, b, tier);
    let net_span = span(
        b.net_assets.won().0,
        NET_MIN - w.margin,
        NET_MAX + w.margin,
        |x| {
            let b2 = PartnerInput {
                net_assets: NetAssets::new(x).unwrap(),
                ..*b
            };
            oracle(a, &b2) == report
        },
    );
    let take_home_span = span(
        b.take_home_monthly.won().0,
        0,
        TAKE_HOME_MAX + 10_000_000,
        |x| {
            let b2 = PartnerInput {
                take_home_monthly: MonthlyWon::new(x).unwrap(),
                ..*b
            };
            oracle(a, &b2) == report
        },
    );
    let spending_span = span(
        b.spending_monthly.won().0,
        0,
        SPENDING_MAX + 10_000_000,
        |x| {
            let b2 = PartnerInput {
                spending_monthly: MonthlyWon::new(x).unwrap(),
                ..*b
            };
            oracle(a, &b2) == report
        },
    );
    if net_span < net_wanted {
        return Err(format!(
            "B net assets pinned to a span of {net_span} won, under one tier width {net_wanted} ({tier:?})"
        ));
    }
    if take_home_span < NARROWEST_MONEY_BAND.0 {
        return Err(format!(
            "B take-home pinned to a span of {take_home_span} won, under the narrowest band {}",
            NARROWEST_MONEY_BAND.0
        ));
    }
    if spending_span < NARROWEST_MONEY_BAND.0 {
        return Err(format!(
            "B spending pinned to a span of {spending_span} won, under the narrowest band {}",
            NARROWEST_MONEY_BAND.0
        ));
    }
    Ok(Found {
        net_span,
        net_wanted,
        take_home_span,
        spending_span,
    })
}

fn table() -> PercentileTable {
    serde_json::from_str(TABLE).unwrap()
}

#[test]
fn no_inversion_holds_for_generated_couples() {
    holds_for("synthetic", TABLE);
}

#[test]
fn no_inversion_holds_for_the_published_table() {
    holds_for("kosis-2026", KOSIS_TABLE);
}

fn holds_for(name: &str, json: &str) {
    let started = Instant::now();
    let seed = seed();
    let t: PercentileTable = serde_json::from_str(json).unwrap();
    let w = widths(&t);
    let oracle =
        |a: &PartnerInput, b: &PartnerInput| -> SharedReport { shared_report(a, b, &t).unwrap() };
    let mut tiers = [0usize; 4];
    let mut min_net_ratio = f64::INFINITY;
    let mut min_take_home = i64::MAX;
    let mut min_spending = i64::MAX;
    for (i, (a, b)) in couples(seed, COUPLES).iter().enumerate() {
        let found = check(&oracle, &t, &w, a, b)
            .unwrap_or_else(|e| panic!("seed {seed:#x}, couple {i}: {e}\nA = {a:?}\nB = {b:?}"));
        tiers[shared_report(a, b, &t).unwrap().tier as usize] += 1;
        min_net_ratio = min_net_ratio.min(found.net_span as f64 / found.net_wanted as f64);
        min_take_home = min_take_home.min(found.take_home_span);
        min_spending = min_spending.min(found.spending_span);
    }
    println!(
        "no_inversion ({name}): seed {seed:#x}, {COUPLES} couples checked in {:.1?}",
        started.elapsed()
    );
    println!(
        "no_inversion ({name}): tiers GROWTH/STABLE/PRIME/PREMIER = {tiers:?}; narrowest B net-asset span = {min_net_ratio:.3} tier widths; narrowest B take-home span = {min_take_home} won; narrowest B spending span = {min_spending} won (band {})",
        NARROWEST_MONEY_BAND.0
    );
    assert!(
        tiers.iter().all(|n| *n >= 100),
        "the generator must reach every tier: {tiers:?}"
    );
}

fn caught<R: PartialEq>(oracle: impl Fn(&PartnerInput, &PartnerInput) -> R) -> usize {
    let t = table();
    let w = widths(&t);
    couples(DEFAULT_SEED, 200)
        .iter()
        .filter(|(a, b)| check(&oracle, &t, &w, a, b).is_err())
        .count()
}

/// The same search must catch reports that leak each searched field: raw combined
/// take-home or spending in 10만-won steps, or combined net assets in 1억-won steps,
/// next to the real report.
#[test]
fn no_inversion_search_catches_leaky_reports() {
    let t = table();
    let report = |a: &PartnerInput, b: &PartnerInput| shared_report(a, b, &t).unwrap();
    let take_home = caught(|a, b| {
        let sum = a.take_home_monthly.won().0 + b.take_home_monthly.won().0;
        (report(a, b), sum / 100_000)
    });
    let spending = caught(|a, b| {
        let sum = a.spending_monthly.won().0 + b.spending_monthly.won().0;
        (report(a, b), sum / 100_000)
    });
    let net = caught(|a, b| {
        let sum = a.net_assets.won().0 + b.net_assets.won().0;
        (report(a, b), sum.div_euclid(100_000_000))
    });
    assert!(
        take_home > 0 && spending > 0 && net > 0,
        "the search missed a leak: take-home {take_home}, spending {spending}, net assets {net} couples caught of 200"
    );
}
