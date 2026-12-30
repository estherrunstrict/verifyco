//! The data provider: 간편인증 on the person's phone, then the records for the requested 귀속
//! years. `fake` serves synthetic personas. P10 adds the CODEF provider behind the same trait.

pub mod codef;
pub mod codef_products;
pub mod fake;
pub mod scrape;

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

use crate::secret::{Identity, Secret};
pub use scrape::Scrape;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Where a person's records come from. Object safe, so the server can pick a provider at start.
pub trait Provider: Send + Sync {
    /// Sends the 간편인증 request to the person's phone.
    fn start<'a>(
        &'a self,
        identity: &'a Secret<Identity>,
        method: AuthMethod,
    ) -> BoxFuture<'a, Result<Pending, ProviderError>>;

    /// Waits for the approval on the phone, then returns the records for `years`. A requested
    /// year the provider has no document for comes back with that document absent.
    fn fetch(
        &self,
        pending: Pending,
        years: TaxYears,
    ) -> BoxFuture<'_, Result<Scrape, ProviderError>>;
}

/// The 간편인증 app the person approves in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    Kakao,
    Naver,
    Pass,
    Toss,
}

/// A started 간편인증 request. `fetch` consumes it.
#[derive(Debug, PartialEq, Eq)]
pub struct Pending {
    handle: Handle,
}

impl Pending {
    pub(crate) fn new(handle: Handle) -> Self {
        Self { handle }
    }

    /// The id the approval stand-in and the fake's `approve` and `cancel` take.
    pub fn handle(&self) -> &Handle {
        &self.handle
    }
}

/// An opaque, unguessable id for one pending request. It names no person. `Display` gives the
/// id for the approval stand-in's URL, and `Debug` hides it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Handle(String);

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Handle(..)")
    }
}

impl Handle {
    pub(crate) fn new(id: String) -> Self {
        Self(id)
    }

    pub fn parse(id: &str) -> Option<Self> {
        if id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return None;
        }
        Some(Self(id.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why a fetch failed. Each carries a code and at most a field name, never response text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderError {
    /// The person declined on the phone.
    Cancelled,
    /// The person did not approve in time.
    TimedOut,
    /// The provider knows no such person or request.
    NotFound,
    /// The target public institution is outside its daily operating or issuance hours.
    ServiceHours,
    /// The provider or an institution behind it is down.
    Unavailable,
    /// A response lacked or garbled the named field.
    Malformed { field: &'static str },
}

impl ProviderError {
    pub fn code(self) -> &'static str {
        match self {
            ProviderError::Cancelled => "cancelled",
            ProviderError::TimedOut => "timed_out",
            ProviderError::NotFound => "not_found",
            ProviderError::ServiceHours => "service_hours",
            ProviderError::Unavailable => "unavailable",
            ProviderError::Malformed { .. } => "malformed",
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProviderError::Malformed { field } => write!(f, "malformed: {field}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for ProviderError {}

/// A calendar day in Korea. The enclave has no date crate, and needs no more than this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CivilDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl CivilDate {
    /// Refuses a day that is not on the calendar.
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let leap =
            year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return None,
        };
        (1..=days)
            .contains(&day)
            .then_some(Self { year, month, day })
    }

    /// Calendar day in Korea (UTC+9) for a Unix timestamp in seconds.
    pub fn from_unix_korea(unix_secs: i64) -> Self {
        let days = (unix_secs.saturating_add(9 * 3600)).div_euclid(86_400);
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (yoe + era * 400 + i64::from(month <= 2)).clamp(1, i64::from(u16::MAX)) as u16;
        Self { year, month, day }
    }
}

/// The month and day from which last year's 소득금액증명 can be issued to everyone. Wage earners
/// get it after the March 지급명세서 filing, but people with business income only after the May
/// 종합소득세 filing, so June 1 covers both. Provisional: P10 confirms the cutover with CODEF.
pub const INCOME_CERTIFICATE_FROM: (u8, u8) = (6, 1);

/// The three 귀속 years a fetch asks for, oldest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxYears([u16; 3]);

impl TaxYears {
    /// The three most recent 귀속 years whose 소득금액증명 is issued by `today` (decision 8).
    pub fn last_three(today: CivilDate) -> Self {
        let back = if (today.month, today.day) >= INCOME_CERTIFICATE_FROM {
            1
        } else {
            2
        };
        let newest = today.year.saturating_sub(back).max(2);
        Self([newest - 2, newest - 1, newest])
    }

    pub fn years(self) -> [u16; 3] {
        self.0
    }

    pub fn contains(self, year: u16) -> bool {
        self.0.contains(&year)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(year: u16, month: u8, day: u8) -> CivilDate {
        CivilDate::new(year, month, day).unwrap()
    }

    #[test]
    fn last_three_moves_on_june_first() {
        assert_eq!(
            TaxYears::last_three(day(2026, 5, 31)).years(),
            [2022, 2023, 2024]
        );
        assert_eq!(
            TaxYears::last_three(day(2026, 6, 1)).years(),
            [2023, 2024, 2025]
        );
        assert_eq!(
            TaxYears::last_three(day(2026, 12, 12)).years(),
            [2023, 2024, 2025]
        );
        assert_eq!(
            TaxYears::last_three(day(2027, 1, 1)).years(),
            [2023, 2024, 2025]
        );
    }

    #[test]
    fn civil_dates_off_the_calendar_are_refused() {
        assert!(CivilDate::new(2024, 2, 29).is_some());
        for (y, m, d) in [(2026, 2, 29), (2026, 4, 31), (2026, 13, 1), (2026, 1, 0)] {
            assert!(CivilDate::new(y, m, d).is_none(), "{y}-{m}-{d}");
        }
    }

    #[test]
    fn errors_print_only_a_code_and_a_field() {
        assert_eq!(ProviderError::Cancelled.to_string(), "cancelled");
        assert_eq!(
            ProviderError::Malformed { field: "years" }.to_string(),
            "malformed: years"
        );
    }
}
