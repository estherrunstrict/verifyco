//! The tests every provider passes, written against the `Provider` trait. P10 runs the same
//! `contract` against the CODEF sandbox with its own `Harness`.

use std::time::Duration;

use enclave::{
    AuthMethod, BirthDate, Carrier, CivilDate, FakeProvider, Handle, Identity, Provider,
    ProviderError, Secret, TaxYears,
};

/// What the contract needs from a provider beyond the trait: people it knows, and the phone.
trait Harness {
    type P: Provider;
    fn provider(&self) -> &Self::P;
    /// A person the provider has records for, with three complete years and no arrears.
    fn known(&self) -> Identity;
    /// A person the provider has no records for.
    fn unknown(&self) -> Identity;
    fn approve(&self, handle: &Handle);
    fn cancel(&self, handle: &Handle);
    /// A provider like `provider()` that gives up waiting after `timeout`.
    fn with_timeout(&self, timeout: Duration) -> Self::P;
}

struct Fake(FakeProvider);

fn person(name: &str) -> Identity {
    Identity {
        name: name.to_owned(),
        birth_date: BirthDate {
            year: 1994,
            month: 3,
            day: 9,
        },
        phone: "01000000000".into(),
        carrier: Carrier::LgUplus,
    }
}

impl Harness for Fake {
    type P = FakeProvider;
    fn provider(&self) -> &FakeProvider {
        &self.0
    }
    fn known(&self) -> Identity {
        person("테스트 steady")
    }
    fn unknown(&self) -> Identity {
        person("테스트 nobody")
    }
    fn approve(&self, handle: &Handle) {
        assert!(self.0.approve(handle));
    }
    fn cancel(&self, handle: &Handle) {
        assert!(self.0.cancel(handle));
    }
    fn with_timeout(&self, timeout: Duration) -> FakeProvider {
        FakeProvider::new().with_timeout(timeout)
    }
}

fn years() -> TaxYears {
    TaxYears::last_three(CivilDate::new(2026, 12, 12).unwrap())
}

async fn contract<H: Harness>(h: &H) {
    let provider = h.provider();

    // An approved fetch returns one entry per requested year, in order, and nothing else.
    let known = Secret::new(h.known());
    let pending = provider.start(&known, AuthMethod::Kakao).await.unwrap();
    h.approve(pending.handle());
    let scrape = provider.fetch(pending, years()).await.unwrap();
    let got: Vec<u16> = scrape.years.iter().map(|y| y.year).collect();
    assert_eq!(got, years().years());
    assert!(
        scrape
            .years
            .iter()
            .all(|y| y.income.is_some() && y.card_and_cash.is_some() && y.health_paid.is_some())
    );
    assert_eq!(scrape.arrears.national_tax, Some(false));
    assert_eq!(format!("{scrape:?}"), "Scrape(..)");
    assert_eq!(format!("{known:?}"), "Secret(..)");

    // Two requests get two handles.
    let a = provider.start(&known, AuthMethod::Pass).await.unwrap();
    let b = provider.start(&known, AuthMethod::Pass).await.unwrap();
    assert_ne!(a.handle(), b.handle());
    h.cancel(a.handle());
    h.cancel(b.handle());
    assert_eq!(
        provider.fetch(a, years()).await.unwrap_err(),
        ProviderError::Cancelled
    );
    assert_eq!(
        provider.fetch(b, years()).await.unwrap_err(),
        ProviderError::Cancelled
    );

    // An unknown person is NotFound, and the error names nothing about them.
    let unknown = Secret::new(h.unknown());
    let err = provider
        .start(&unknown, AuthMethod::Kakao)
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::NotFound);
    assert_eq!(err.to_string(), "not_found");

    // No approval within the timeout is TimedOut.
    let slow = h.with_timeout(Duration::from_millis(100));
    let pending = slow.start(&known, AuthMethod::Kakao).await.unwrap();
    assert_eq!(
        slow.fetch(pending, years()).await.unwrap_err(),
        ProviderError::TimedOut
    );
}

#[tokio::test]
async fn fake_provider_meets_the_contract() {
    contract(&Fake(FakeProvider::new())).await;
}

#[test]
fn provider_is_object_safe() {
    let boxed: Box<dyn Provider> = Box::new(FakeProvider::new());
    drop(boxed);
}
