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
//! The verified report adds two properties. For three-year couples, varying any one of B's
//! yearly take-home or spending values, the matching values must span at least one narrowest
//! band in monthly terms. For typed net assets, B fixed and A's typed value swept as repeated
//! rooms would, the B values consistent with every resulting tier must span at least
//! `NARROWEST_NET_ASSET_TIER`.
//!
//! Run with `--no-capture` to see the seed and counts. Set `NO_INVERSION_SEED` to reproduce a run.

use std::time::Instant;

use engine::{
    AllowanceToParents, Arrears, BirthYear, Check, MIN_COMBINED_NET_ASSET_BAND, MarriagePlan,
    MonthlyWon, NARROWEST_MONEY_BAND, NARROWEST_NET_ASSET_TIER, NetAssets, OtherTransfers,
    PartnerInput, PercentileTable, RentByTransfer, Sex, SharedReport, Tier, VerifiedInput,
    YearFigures, Years, self_typed_marriage_plan, shared_report, verified_marriage_plan,
    verified_report,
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
            AllowanceToParents::From2500kTo4000k,
            AllowanceToParents::From4000k,
        ]),
        rent_by_transfer: rng.pick(&[
            RentByTransfer::None,
            RentByTransfer::Under500k,
            RentByTransfer::From500kTo1m,
            RentByTransfer::From1mTo1500k,
            RentByTransfer::From1500k,
            RentByTransfer::From2500kTo4000k,
            RentByTransfer::From4000k,
        ]),
        other_transfers: rng.pick(&[
            OtherTransfers::None,
            OtherTransfers::Under300k,
            OtherTransfers::From300kTo700k,
            OtherTransfers::From700kTo1500k,
            OtherTransfers::From1500k,
            OtherTransfers::From2500kTo4000k,
            OtherTransfers::From4000k,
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

/// Minimum non-invertible net-asset span for this couple: the dense combined band floor
/// (`MIN_COMBINED_NET_ASSET_BAND`, 1,500만 원), capped by the couple's tier width when a
/// synthetic table has a bounded tier between 1,000만 and 1,500만 원.
fn wanted_net_span(t: &PercentileTable, a: &PartnerInput, b: &PartnerInput, tier: Tier) -> i64 {
    let tier_w = tier_width(t, a.birth_year, b.birth_year, tier).unwrap_or_else(|| {
        [Tier::Stable, Tier::Prime]
            .into_iter()
            .filter_map(|tier| tier_width(t, a.birth_year, b.birth_year, tier))
            .max()
            .unwrap()
    });
    tier_w.clamp(NARROWEST_NET_ASSET_TIER.0, MIN_COMBINED_NET_ASSET_BAND.0)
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
    let oracle = |a: &PartnerInput, b: &PartnerInput| -> (SharedReport, MarriagePlan) {
        (
            shared_report(a, b, &t).unwrap(),
            self_typed_marriage_plan(a, b, &t).unwrap(),
        )
    };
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
        (report(a, b), sum.div_euclid(5_000_000))
    });
    assert!(
        take_home > 0 && spending > 0 && net > 0,
        "the search missed a leak: take-home {take_home}, spending {spending}, net assets {net} couples caught of 200"
    );
}

// ---- Verified report: three years of income ----

/// The generator's yearly ranges, and the years a partner may bring.
const ANNUAL_TAKE_HOME_MAX: i64 = 12 * TAKE_HOME_MAX;
const ANNUAL_SPENDING_MAX: i64 = 12 * SPENDING_MAX;
const YEARS: [i64; 3] = [2023, 2024, 2025];
/// A yearly value must stay hidden within one narrowest band of its monthly value.
const ANNUAL_BAND: i64 = 12 * NARROWEST_MONEY_BAND.0;

fn year(rng: &mut Rng, y: i64) -> YearFigures {
    let take_home = match rng.below(10) {
        0 => 0,
        1..=7 => rng.range(18_000_000, 84_000_000),
        _ => rng.range(0, ANNUAL_TAKE_HOME_MAX),
    };
    YearFigures::new(y, take_home, rng.range(0, ANNUAL_SPENDING_MAX)).unwrap()
}

fn verified(rng: &mut Rng, checked: [bool; 3]) -> VerifiedInput {
    let base = partner(rng);
    let mut years: Vec<i64> = YEARS.to_vec();
    let keep = 1 + rng.below(3) as usize;
    while years.len() > keep {
        years.remove(rng.below(years.len() as u64) as usize);
    }
    let years = Years::new(years.into_iter().map(|y| year(rng, y)).collect()).unwrap();
    let mut check = |taken: bool| match (taken, rng.below(4)) {
        (false, _) => Check::NotChecked,
        (true, 0) => Check::Found,
        (true, _) => Check::Clear,
    };
    VerifiedInput {
        years,
        net_assets: base.net_assets,
        sex: base.sex,
        birth_year: base.birth_year,
        allowance_to_parents: base.allowance_to_parents,
        rent_by_transfer: base.rent_by_transfer,
        other_transfers: base.other_transfers,
        arrears: Arrears {
            national_tax: check(checked[0]),
            local_tax: check(checked[1]),
            health_insurance: check(checked[2]),
        },
    }
}

fn verified_couples(seed: u64, n: usize) -> Vec<(VerifiedInput, VerifiedInput)> {
    let mut rng = Rng(seed ^ 0x3EA5);
    (0..n)
        .map(|_| {
            let checked = [rng.below(4) > 0, rng.below(4) > 0, rng.below(4) > 0];
            (verified(&mut rng, checked), verified(&mut rng, checked))
        })
        .collect()
}

/// B with one yearly value replaced.
fn with_year(
    b: &VerifiedInput,
    i: usize,
    take_home: Option<i64>,
    spending: Option<i64>,
) -> VerifiedInput {
    let years = b
        .years
        .as_slice()
        .iter()
        .enumerate()
        .map(|(k, y)| {
            if k != i {
                return *y;
            }
            YearFigures::new(
                i64::from(y.year()),
                take_home.unwrap_or(y.take_home_annual().won().0),
                spending.unwrap_or(y.spending_annual().won().0),
            )
            .unwrap()
        })
        .collect();
    VerifiedInput {
        years: Years::new(years).unwrap(),
        ..b.clone()
    }
}

/// The narrowest span, over B's years and both yearly fields, of the B values that keep the report.
fn yearly_span<R: PartialEq>(
    oracle: &impl Fn(&VerifiedInput, &VerifiedInput) -> R,
    a: &VerifiedInput,
    b: &VerifiedInput,
) -> Result<i64, String> {
    let report = oracle(a, b);
    let mut narrowest = i64::MAX;
    for (i, y) in b.years.as_slice().iter().enumerate() {
        let take_home = span(
            y.take_home_annual().won().0,
            0,
            ANNUAL_TAKE_HOME_MAX + 120_000_000,
            |x| oracle(a, &with_year(b, i, Some(x), None)) == report,
        );
        let spending = span(
            y.spending_annual().won().0,
            0,
            ANNUAL_SPENDING_MAX + 120_000_000,
            |x| oracle(a, &with_year(b, i, None, Some(x))) == report,
        );
        for (field, s) in [
            ("take_home_annual", take_home),
            ("spending_annual", spending),
        ] {
            if s < ANNUAL_BAND {
                return Err(format!(
                    "B {field} of {} pinned to a span of {s} won a year, under 12 x the narrowest band {}",
                    y.year(),
                    NARROWEST_MONEY_BAND.0
                ));
            }
            narrowest = narrowest.min(s);
        }
    }
    Ok(narrowest)
}

#[test]
fn three_year_no_inversion_holds_for_the_synthetic_table() {
    three_year_holds_for("synthetic", TABLE);
}

#[test]
fn three_year_no_inversion_holds_for_the_published_table() {
    three_year_holds_for("kosis-2026", KOSIS_TABLE);
}

fn three_year_holds_for(name: &str, json: &str) {
    let started = Instant::now();
    let seed = seed();
    let t: PercentileTable = serde_json::from_str(json).unwrap();
    let oracle = |a: &VerifiedInput, b: &VerifiedInput| {
        (
            verified_report(a, b, &t).unwrap(),
            verified_marriage_plan(a, b, &t).unwrap(),
        )
    };
    let mut by_years = [0usize; 3];
    let mut narrowest = i64::MAX;
    for (i, (a, b)) in verified_couples(seed, COUPLES).iter().enumerate() {
        let s = yearly_span(&oracle, a, b)
            .unwrap_or_else(|e| panic!("seed {seed:#x}, couple {i}: {e}\nA = {a:?}\nB = {b:?}"));
        narrowest = narrowest.min(s);
        let used = oracle(a, b).0.three_year.unwrap().years_used;
        by_years[usize::from(used) - 1] += 1;
    }
    println!(
        "three_year no_inversion ({name}): seed {seed:#x}, {COUPLES} couples checked in {:.1?}; years_used 1/2/3 = {by_years:?}; three-year cases = {}",
        started.elapsed(),
        by_years[2]
    );
    println!(
        "three_year no_inversion ({name}): narrowest B yearly span = {narrowest} won a year (limit {ANNUAL_BAND}, 12 x {})",
        NARROWEST_MONEY_BAND.0
    );
    assert!(
        by_years.iter().all(|n| *n >= 100),
        "the generator must reach every years_used: {by_years:?}"
    );
}

/// The search must catch a report that leaks B's yearly figures: the raw combined take-home of
/// each year in 10만-won monthly steps next to the real report.
#[test]
fn no_inversion_three_year_search_catches_a_leaky_report() {
    let t = table();
    let leaky = |a: &VerifiedInput, b: &VerifiedInput| {
        let per_year: Vec<i64> = YEARS
            .iter()
            .map(|y| {
                [a, b]
                    .iter()
                    .flat_map(|p| p.years.as_slice().iter())
                    .filter(|f| i64::from(f.year()) == *y)
                    .map(|f| f.take_home_annual().won().0 / 12 / 100_000)
                    .sum()
            })
            .collect();
        (verified_report(a, b, &t).unwrap(), per_year)
    };
    let caught = verified_couples(DEFAULT_SEED, 200)
        .iter()
        .filter(|(a, b)| yearly_span(&leaky, a, b).is_err())
        .count();
    assert!(caught > 0, "the search missed a per-year take-home leak");
}

// ---- Verified report: a typed net-asset value retyped room after room ----

/// How many couples the sweep checks per table. Each couple re-runs the report for every
/// swept A value at every probe, so it runs fewer couples than the yearly property.
const SWEEP_COUPLES: usize = 200;
/// A's typed value moves in half bands, finer than the band, so the sweep would see a report
/// that used the exact sum.
const SWEEP_STEP: i64 = NARROWEST_NET_ASSET_TIER.0 / 2;

/// The B net-asset values consistent with every output the sweep produced must span at least
/// one `NARROWEST_NET_ASSET_TIER`.
fn sweep_span<R: PartialEq>(
    oracle: &impl Fn(&VerifiedInput, &VerifiedInput) -> R,
    a: &VerifiedInput,
    b: &VerifiedInput,
    lo: i64,
    hi: i64,
) -> i64 {
    let with_net = |p: &VerifiedInput, x: i64| VerifiedInput {
        net_assets: NetAssets::new(x).unwrap(),
        ..p.clone()
    };
    let swept: Vec<(VerifiedInput, R)> = (lo..=hi)
        .step_by(SWEEP_STEP as usize)
        .map(|x| {
            let a2 = with_net(a, x);
            let out = oracle(&a2, b);
            (a2, out)
        })
        .collect();
    span(b.net_assets.won().0, lo, hi, |x| {
        let b2 = with_net(b, x);
        swept.iter().all(|(a2, out)| oracle(a2, &b2) == *out)
    })
}

#[test]
fn no_inversion_net_asset_sweep_holds_for_the_synthetic_table() {
    net_asset_sweep_holds_for("synthetic", TABLE);
}

#[test]
fn no_inversion_net_asset_sweep_holds_for_the_published_table() {
    net_asset_sweep_holds_for("kosis-2026", KOSIS_TABLE);
}

fn net_asset_sweep_holds_for(name: &str, json: &str) {
    let started = Instant::now();
    let seed = seed();
    let t: PercentileTable = serde_json::from_str(json).unwrap();
    let w = widths(&t);
    let (lo, hi) = (NET_MIN - w.margin, NET_MAX + w.margin);
    let oracle = |a: &VerifiedInput, b: &VerifiedInput| {
        (
            verified_report(a, b, &t).unwrap().tier,
            verified_marriage_plan(a, b, &t)
                .unwrap()
                .combined_asset_band,
        )
    };
    let mut narrowest = i64::MAX;
    for (i, (a, b)) in verified_couples(seed, SWEEP_COUPLES).iter().enumerate() {
        let s = sweep_span(&oracle, a, b, lo, hi);
        assert!(
            s >= NARROWEST_NET_ASSET_TIER.0,
            "seed {seed:#x}, couple {i}: B net assets pinned to {s} won by sweeping A, under {}\nA = {a:?}\nB = {b:?}",
            NARROWEST_NET_ASSET_TIER.0
        );
        narrowest = narrowest.min(s);
    }
    println!(
        "net_asset sweep ({name}): seed {seed:#x}, {SWEEP_COUPLES} couples, A swept over {lo}..={hi} in {SWEEP_STEP}-won steps, in {:.1?}; narrowest B span = {narrowest} won (limit {})",
        started.elapsed(),
        NARROWEST_NET_ASSET_TIER.0
    );
}

/// The sweep must catch a tier taken from the exact sum of the typed values.
#[test]
fn no_inversion_net_asset_sweep_catches_an_exact_sum() {
    let t = table();
    let w = widths(&t);
    let exact = |a: &VerifiedInput, b: &VerifiedInput| {
        let sum = a.net_assets.won().0 + b.net_assets.won().0;
        [Tier::Premier, Tier::Prime, Tier::Stable]
            .into_iter()
            .find(|tier| {
                let (floor, _) = t.tier_bounds(a.birth_year, b.birth_year, *tier).unwrap();
                sum >= floor.unwrap().0
            })
            .unwrap_or(Tier::Growth)
    };
    let caught = verified_couples(DEFAULT_SEED, 20)
        .iter()
        .filter(|(a, b)| {
            sweep_span(&exact, a, b, NET_MIN - w.margin, NET_MAX + w.margin)
                < NARROWEST_NET_ASSET_TIER.0
        })
        .count();
    assert!(caught > 0, "the sweep missed an exact-sum tier");
}
