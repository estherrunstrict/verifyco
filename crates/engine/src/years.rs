//! The couple's three-year income view (decision 8). Every figure is for the couple combined
//! and banded. Each partner's yearly figures pass through `band::coarse_year` before anything
//! else, so the view depends on the other partner only through flow bands.

use serde::{Deserialize, Serialize};

use crate::band::{
    MoneyBand, PercentBand, coarse_year, rate_band, savings_band, trend_of, variation_of,
};
use crate::report::ReportError;
use crate::types::{MAX_YEARS, VerifiedInput, check_span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variation {
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trend {
    Rising,
    Flat,
    Falling,
}

/// What the shared report shows of the couple's years. No field names a partner or a year.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreeYear {
    /// The fewer years either partner has. It never says which partner had fewer.
    pub years_used: u8,
    /// Savings capacity at the mean of the combined yearly figures.
    pub average_savings: MoneyBand,
    /// Savings capacity in the couple's lowest year.
    pub weak_year_savings: MoneyBand,
    /// How far the combined take-home moved from its mean. Absent when `years_used` is 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variation: Option<Variation>,
    /// The combined take-home from the first year to the last. Absent when `years_used` is 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trend: Option<Trend>,
}

/// Every won figure here is carried times `SCALE`, so a partner's mean over any count of years
/// up to `MAX_YEARS` is an exact integer and nothing rounds.
const SCALE: i64 = 6;
const _: () = {
    let mut n = 1;
    while n <= MAX_YEARS as i64 {
        assert!(SCALE % n == 0);
        n += 1;
    }
};

/// The three-year view and the savings rate over the same mean.
pub(crate) struct Household {
    pub(crate) three_year: ThreeYear,
    pub(crate) savings_rate: PercentBand,
}

/// One partner's coarse figures on the couple's years, times `SCALE`. A year the partner lacks
/// counts at the mean of the partner's own years.
struct Series {
    take_home: [i64; MAX_YEARS],
    outflow: [i64; MAX_YEARS],
    rent: i64,
}

fn series(p: &VerifiedInput, axis: &[u16]) -> Series {
    let years = p.years.as_slice();
    let n = years.len() as i64;
    let coarse = |i: usize| coarse_year(p, &years[i]);
    let (mut fill_take_home, mut fill_outflow) = (0, 0);
    for i in 0..years.len() {
        fill_take_home += coarse(i).take_home * SCALE / n;
        fill_outflow += coarse(i).outflow * SCALE / n;
    }
    let mut s = Series {
        take_home: [0; MAX_YEARS],
        outflow: [0; MAX_YEARS],
        rent: coarse(0).rent * SCALE,
    };
    for (slot, year) in axis.iter().enumerate() {
        (s.take_home[slot], s.outflow[slot]) = match years.iter().position(|y| y.year() == *year) {
            Some(i) => (coarse(i).take_home * SCALE, coarse(i).outflow * SCALE),
            None => (fill_take_home, fill_outflow),
        };
    }
    s
}

/// The couple's years: every calendar year either partner has, in order.
fn axis(a: &VerifiedInput, b: &VerifiedInput) -> Result<([u16; MAX_YEARS], usize), ReportError> {
    let (ya, yb) = (a.years.as_slice(), b.years.as_slice());
    let first = ya[0].year().min(yb[0].year());
    let last = ya[ya.len() - 1].year().max(yb[yb.len() - 1].year());
    check_span(first, last).map_err(ReportError::Years)?;
    let mut axis = [0; MAX_YEARS];
    let mut len = 0;
    for year in first..=last {
        if ya.iter().chain(yb).any(|y| y.year() == year) {
            axis[len] = year;
            len += 1;
        }
    }
    Ok((axis, len))
}

/// The couple's three-year view. The same when `a` and `b` swap.
pub(crate) fn three_year(a: &VerifiedInput, b: &VerifiedInput) -> Result<Household, ReportError> {
    let (axis, len) = axis(a, b)?;
    let axis = &axis[..len];
    let (sa, sb) = (series(a, axis), series(b, axis));
    let rent = sa.rent.max(sb.rent);
    let mut take_home = [0; MAX_YEARS];
    let mut savings = [0; MAX_YEARS];
    for i in 0..len {
        take_home[i] = sa.take_home[i] + sb.take_home[i];
        savings[i] = take_home[i] - sa.outflow[i] - sb.outflow[i] - rent;
    }
    let (take_home, savings) = (&take_home[..len], &savings[..len]);
    let n = len as i64;
    let total_take_home: i64 = take_home.iter().sum();
    let total_savings: i64 = savings.iter().sum();
    let weakest = *savings
        .iter()
        .min()
        .expect("a couple has at least one year");
    let years_used = a.years.as_slice().len().min(b.years.as_slice().len());
    let (variation, trend) = if years_used >= 2 {
        let deviation = take_home
            .iter()
            .map(|t| (n * t - total_take_home).abs())
            .max()
            .expect("a couple has at least one year");
        (
            Some(variation_of(deviation, total_take_home)),
            Some(trend_of(take_home[0], take_home[len - 1])),
        )
    } else {
        (None, None)
    };
    Ok(Household {
        three_year: ThreeYear {
            years_used: years_used as u8,
            // floor(x / d) reaches an integer edge exactly when x / d does, so the bands are exact.
            average_savings: savings_band(total_savings.div_euclid(SCALE * n)),
            weak_year_savings: savings_band(weakest.div_euclid(SCALE)),
            variation,
            trend,
        },
        // Each coarse take-home is at least the middle of the lowest flow band, so the total > 0.
        savings_rate: rate_band(total_savings, total_take_home),
    })
}
