//! A deterministic provider over synthetic personas. The name `테스트 <persona>` picks the
//! fixture, which is compiled in so the enclave never reads a file.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tokio::sync::oneshot;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::scrape::{IncomeStatement, ScrapeSignals, ScrapedArrears, ScrapedSex, ScrapedYear};
use super::{AuthMethod, BoxFuture, Handle, Pending, Provider, ProviderError, Scrape, TaxYears};
use crate::secret::{Identity, Secret};

/// How long `fetch` waits for the approval unless `with_timeout` says otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

/// The prefix of the identity name that selects a persona.
pub const NAME_PREFIX: &str = "테스트 ";

/// The compiled-in personas, by key.
pub const PERSONAS: [(&str, &str); 10] = [
    (
        "steady",
        include_str!("../../../../fixtures/provider/steady.json"),
    ),
    (
        "rising",
        include_str!("../../../../fixtures/provider/rising.json"),
    ),
    (
        "falling",
        include_str!("../../../../fixtures/provider/falling.json"),
    ),
    (
        "one-year",
        include_str!("../../../../fixtures/provider/one-year.json"),
    ),
    (
        "two-year",
        include_str!("../../../../fixtures/provider/two-year.json"),
    ),
    (
        "national-tax",
        include_str!("../../../../fixtures/provider/national-tax.json"),
    ),
    (
        "local-tax",
        include_str!("../../../../fixtures/provider/local-tax.json"),
    ),
    (
        "health-premium",
        include_str!("../../../../fixtures/provider/health-premium.json"),
    ),
    (
        "cancel",
        include_str!("../../../../fixtures/provider/cancel.json"),
    ),
    (
        "timeout",
        include_str!("../../../../fixtures/provider/timeout.json"),
    ),
];

/// What the persona does on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Approval {
    /// Waits for `approve` or `cancel`.
    Approve,
    /// Declines at once.
    Cancel,
    /// Never answers, so `fetch` times out. `approve` is ignored.
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Approve,
    Cancel,
}

/// A fixture file. The name is kept only to mark the person synthetic and is never read.
#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct Persona {
    #[allow(dead_code)]
    name: String,
    #[zeroize(skip)]
    approval: Approval,
    birth_year: u16,
    sex: PersonaSex,
    years: Vec<PersonaYear>,
    arrears: PersonaArrears,
}

#[derive(Clone, Copy, Deserialize, Zeroize)]
#[serde(rename_all = "snake_case")]
enum PersonaSex {
    Female,
    Male,
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct PersonaYear {
    year: u16,
    income: Option<PersonaIncome>,
    card_and_cash: Option<i64>,
    health_paid: Option<i64>,
}

#[derive(Clone, Copy, Deserialize, Zeroize)]
#[serde(deny_unknown_fields)]
struct PersonaIncome {
    income: i64,
    decided_tax: i64,
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
struct PersonaArrears {
    national_tax: bool,
    local_tax: bool,
    health_premium: bool,
}

impl Persona {
    fn parse(text: &str) -> Result<Self, ProviderError> {
        serde_json::from_str(text).map_err(|_| ProviderError::Malformed { field: "fixture" })
    }

    /// The scrape a real provider would return for `years`: one entry per requested year, with
    /// the documents this persona has for it.
    fn scrape(&self, years: TaxYears) -> Scrape {
        let years = years
            .years()
            .into_iter()
            .map(|year| match self.years.iter().find(|y| y.year == year) {
                Some(found) => ScrapedYear {
                    year,
                    income: found.income.map(|i| IncomeStatement {
                        income: i.income,
                        decided_tax: i.decided_tax,
                    }),
                    card_and_cash: found.card_and_cash,
                    health_paid: found.health_paid,
                },
                None => ScrapedYear {
                    year,
                    income: None,
                    card_and_cash: None,
                    health_paid: None,
                },
            })
            .collect();
        let latest_health = self
            .years
            .iter()
            .rev()
            .find_map(|y| y.health_paid)
            .unwrap_or(0);
        let nhis_est = (latest_health > 0).then(|| {
            // Back-calculate 2026 wage from employee NHIS+LTC (~4.067% combined) or 3.595% health.
            let health_only = (latest_health * 10_000) / 11_314;
            ((health_only * 100_000) / 3_595).min(1_532_708_760)
        });
        Scrape {
            birth_year: self.birth_year,
            sex: match self.sex {
                PersonaSex::Female => ScrapedSex::Female,
                PersonaSex::Male => ScrapedSex::Male,
            },
            years,
            arrears: ScrapedArrears {
                national_tax: Some(self.arrears.national_tax),
                local_tax: Some(self.arrears.local_tax),
                health_premium: Some(self.arrears.health_premium),
            },
            housing: None,
            signals: ScrapeSignals {
                nhis_current_annual_wage_est: nhis_est,
                ..ScrapeSignals::default()
            },
        }
    }
}

struct Waiting {
    persona: Persona,
    decision: oneshot::Receiver<Decision>,
}

#[derive(Default)]
struct Sessions {
    next: u64,
    waiting: HashMap<Handle, Waiting>,
    /// The phone side of each request that `approve` and `cancel` can answer.
    phones: HashMap<Handle, oneshot::Sender<Decision>>,
    /// The phone side of each `Never` request, held open so the wait ends only at the timeout.
    silent: HashMap<Handle, oneshot::Sender<Decision>>,
}

pub struct FakeProvider {
    timeout: Duration,
    /// Randomly keyed per provider, so handles are unguessable and not valid on another provider.
    seed: RandomState,
    personas: HashMap<String, String>,
    sessions: Mutex<Sessions>,
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeProvider {
    pub fn new() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            seed: RandomState::new(),
            personas: PERSONAS
                .iter()
                .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()))
                .collect(),
            sessions: Mutex::new(Sessions::default()),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Adds or replaces a persona from fixture text, for tests and the example.
    pub fn with_persona(mut self, key: &str, fixture: &str) -> Result<Self, ProviderError> {
        Persona::parse(fixture)?;
        self.personas.insert(key.to_owned(), fixture.to_owned());
        Ok(self)
    }

    /// The person taps 승인. False when the request is unknown, already answered, or its persona
    /// never answers.
    pub fn approve(&self, handle: &Handle) -> bool {
        self.answer(handle, Decision::Approve)
    }

    /// The person taps 취소. False when the request is unknown or already answered.
    pub fn cancel(&self, handle: &Handle) -> bool {
        self.answer(handle, Decision::Cancel)
    }

    fn answer(&self, handle: &Handle, decision: Decision) -> bool {
        let phone = self.sessions().phones.remove(handle);
        phone.is_some_and(|phone| phone.send(decision).is_ok())
    }

    fn sessions(&self) -> MutexGuard<'_, Sessions> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, identity: &Identity) -> Result<Pending, ProviderError> {
        let key = identity
            .name
            .strip_prefix(NAME_PREFIX)
            .ok_or(ProviderError::NotFound)?;
        let text = self.personas.get(key).ok_or(ProviderError::NotFound)?;
        let persona = Persona::parse(text)?;
        let (phone, decision) = oneshot::channel();
        let approval = persona.approval;
        let mut sessions = self.sessions();
        sessions.next += 1;
        let handle = Handle::new(format!(
            "fake-{:016x}{:016x}",
            self.seed.hash_one((sessions.next, 0_u8)),
            self.seed.hash_one((sessions.next, 1_u8))
        ));
        sessions
            .waiting
            .insert(handle.clone(), Waiting { persona, decision });
        match approval {
            Approval::Approve => {
                sessions.phones.insert(handle.clone(), phone);
            }
            Approval::Cancel => {
                let _ = phone.send(Decision::Cancel);
            }
            Approval::Never => {
                sessions.silent.insert(handle.clone(), phone);
            }
        }
        Ok(Pending::new(handle))
    }

    async fn wait(&self, pending: Pending, years: TaxYears) -> Result<Scrape, ProviderError> {
        let handle = pending.handle;
        let Waiting { persona, decision } = self
            .sessions()
            .waiting
            .remove(&handle)
            .ok_or(ProviderError::NotFound)?;
        // Forgets the phone side when the wait ends, also when the caller drops this future.
        let _forget = Forget {
            provider: self,
            handle: &handle,
        };
        let outcome = tokio::time::timeout(self.timeout, decision).await;
        match outcome {
            Ok(Ok(Decision::Approve)) => Ok(persona.scrape(years)),
            Ok(Ok(Decision::Cancel)) | Ok(Err(_)) => Err(ProviderError::Cancelled),
            Err(_) => Err(ProviderError::TimedOut),
        }
    }
}

struct Forget<'a> {
    provider: &'a FakeProvider,
    handle: &'a Handle,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let mut sessions = self.provider.sessions();
        sessions.phones.remove(self.handle);
        sessions.silent.remove(self.handle);
    }
}

impl Provider for FakeProvider {
    fn start<'a>(
        &'a self,
        identity: &'a Secret<Identity>,
        _method: AuthMethod,
    ) -> BoxFuture<'a, Result<Pending, ProviderError>> {
        Box::pin(async move { self.open(identity.expose()) })
    }

    fn fetch(
        &self,
        pending: Pending,
        years: TaxYears,
    ) -> BoxFuture<'_, Result<Scrape, ProviderError>> {
        Box::pin(self.wait(pending, years))
    }
}
