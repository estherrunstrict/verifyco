//! Every persona through `FakeProvider` and `to_verified_input`.

use std::time::{Duration, Instant};

use enclave::{
    Answers, Arrears, AuthMethod, BirthDate, Carrier, Check, CivilDate, FakeProvider, Identity,
    PERSONAS, Pending, Provider, ProviderError, Secret, TaxYears, VerifiedInput, to_verified_input,
};
use engine::{AllowanceToParents, NetAssets, OtherTransfers, RentByTransfer, Won};

fn identity(name: &str) -> Secret<Identity> {
    Secret::new(Identity {
        name: name.to_owned(),
        birth_date: BirthDate {
            year: 1990,
            month: 1,
            day: 1,
        },
        phone: "01000000000".into(),
        rrn_back: String::new(),
        include_wetax: false,
        carrier: Carrier::Kt,
    })
}

fn years_at(year: u16, month: u8, day: u8) -> TaxYears {
    TaxYears::last_three(CivilDate::new(year, month, day).unwrap())
}

fn this_season() -> TaxYears {
    years_at(2026, 12, 12)
}

const ANSWERS: Answers = Answers {
    allowance_to_parents: AllowanceToParents::Under300k,
    rent_by_transfer: RentByTransfer::None,
    other_transfers: OtherTransfers::None,
};

async fn start(provider: &FakeProvider, persona: &str) -> Result<Pending, ProviderError> {
    provider
        .start(&identity(&format!("테스트 {persona}")), AuthMethod::Kakao)
        .await
}

async fn fetch_approved(
    provider: &FakeProvider,
    persona: &str,
    years: TaxYears,
) -> Result<VerifiedInput, ProviderError> {
    let pending = start(provider, persona).await?;
    assert!(provider.approve(pending.handle()), "{persona}");
    let scrape = provider.fetch(pending, years).await?;
    Ok(to_verified_input(scrape, ANSWERS, NetAssets::new(80_000_000).unwrap()).unwrap())
}

fn year_list(input: &VerifiedInput) -> Vec<u16> {
    input.years.as_slice().iter().map(|y| y.year()).collect()
}

fn take_home(input: &VerifiedInput) -> Vec<Won> {
    input
        .years
        .as_slice()
        .iter()
        .map(|y| y.take_home_annual().won())
        .collect()
}

const CLEAR: Arrears = Arrears {
    national_tax: Check::Clear,
    local_tax: Check::Clear,
    health_insurance: Check::Clear,
};

#[tokio::test]
async fn every_approving_persona_converts_with_its_years_and_checks() {
    let provider = FakeProvider::new();
    let expected: [(&str, &[u16], Arrears); 8] = [
        ("steady", &[2023, 2024, 2025], CLEAR),
        ("rising", &[2023, 2024, 2025], CLEAR),
        ("falling", &[2023, 2024, 2025], CLEAR),
        ("one-year", &[2025], CLEAR),
        ("two-year", &[2024, 2025], CLEAR),
        (
            "national-tax",
            &[2023, 2024, 2025],
            Arrears {
                national_tax: Check::Found,
                ..CLEAR
            },
        ),
        (
            "local-tax",
            &[2023, 2024, 2025],
            Arrears {
                local_tax: Check::Found,
                ..CLEAR
            },
        ),
        (
            "health-premium",
            &[2023, 2024, 2025],
            Arrears {
                health_insurance: Check::Found,
                ..CLEAR
            },
        ),
    ];
    for (persona, years, arrears) in expected {
        let input = fetch_approved(&provider, persona, this_season())
            .await
            .unwrap();
        assert_eq!(year_list(&input), years, "{persona}");
        assert_eq!(input.arrears, arrears, "{persona}");
        assert!(
            input
                .years
                .as_slice()
                .iter()
                .all(|y| y.take_home_annual().won() > Won(0)),
            "{persona}"
        );
    }
    assert_eq!(PERSONAS.len(), 10);
}

#[tokio::test]
async fn steady_take_home_is_exact_to_the_won() {
    let input = fetch_approved(&FakeProvider::new(), "steady", this_season())
        .await
        .unwrap();
    // 2025: 49,700,000 - 2,110,000 - 211,000 - 1,777,000 - 2,236,500 (4.5%)
    assert_eq!(
        input.years.as_slice()[2].take_home_annual().won(),
        Won(43_365_500)
    );
    assert_eq!(
        input.years.as_slice()[2].spending_annual().won(),
        Won(18_300_000)
    );
    assert_eq!(input.net_assets, NetAssets::new(80_000_000).unwrap());
    assert_eq!(input.allowance_to_parents, AllowanceToParents::Under300k);
}

#[tokio::test]
async fn rising_rises_and_falling_falls() {
    let provider = FakeProvider::new();
    let rising = take_home(
        &fetch_approved(&provider, "rising", this_season())
            .await
            .unwrap(),
    );
    assert!(rising.windows(2).all(|w| w[0] < w[1]), "{rising:?}");
    let falling = take_home(
        &fetch_approved(&provider, "falling", this_season())
            .await
            .unwrap(),
    );
    assert!(falling.windows(2).all(|w| w[0] > w[1]), "{falling:?}");
}

#[tokio::test]
async fn a_year_the_persona_lacks_is_missing() {
    // From June 2027 the newest year is 2026, which no fixture holds.
    let input = fetch_approved(&FakeProvider::new(), "steady", years_at(2027, 6, 1))
        .await
        .unwrap();
    assert_eq!(year_list(&input), [2024, 2025]);
}

#[tokio::test]
async fn cancel_persona_is_cancelled_at_once() {
    let provider = FakeProvider::new();
    let pending = start(&provider, "cancel").await.unwrap();
    assert!(!provider.approve(pending.handle()));
    let started = Instant::now();
    assert_eq!(
        provider.fetch(pending, this_season()).await.unwrap_err(),
        ProviderError::Cancelled
    );
    assert!(started.elapsed() < Duration::from_millis(100));
}

#[tokio::test]
async fn timeout_persona_ignores_approval_and_times_out() {
    let provider = FakeProvider::new().with_timeout(Duration::from_millis(200));
    let pending = start(&provider, "timeout").await.unwrap();
    assert!(!provider.approve(pending.handle()));
    let started = Instant::now();
    assert_eq!(
        provider.fetch(pending, this_season()).await.unwrap_err(),
        ProviderError::TimedOut
    );
    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(200) && waited < Duration::from_millis(400));
}

#[tokio::test]
async fn cancel_on_the_phone_cancels_an_approving_persona() {
    let provider = FakeProvider::new();
    let pending = start(&provider, "steady").await.unwrap();
    assert!(provider.cancel(pending.handle()));
    assert!(!provider.approve(pending.handle()), "answered once only");
    assert_eq!(
        provider.fetch(pending, this_season()).await.unwrap_err(),
        ProviderError::Cancelled
    );
}

#[tokio::test]
async fn approval_after_the_wait_starts_is_seen() {
    let provider = std::sync::Arc::new(FakeProvider::new());
    let pending = start(&provider, "rising").await.unwrap();
    let handle = pending.handle().clone();
    let approver = provider.clone();
    let tap = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        approver.approve(&handle)
    });
    let scrape = provider.fetch(pending, this_season()).await.unwrap();
    assert!(tap.await.unwrap());
    assert_eq!(format!("{scrape:?}"), "Scrape(..)");
}

#[tokio::test]
async fn handles_are_unguessable_hidden_and_tied_to_their_provider() {
    let (a, b) = (FakeProvider::new(), FakeProvider::new());
    let pending = start(&a, "steady").await.unwrap();
    let id = pending.handle().to_string();
    assert!(id.starts_with("fake-") && id.len() == 5 + 32, "{id}");
    assert_eq!(format!("{:?}", pending.handle()), "Handle(..)");
    assert!(!b.approve(pending.handle()));
    assert_eq!(
        b.fetch(pending, this_season()).await.unwrap_err(),
        ProviderError::NotFound
    );
}

#[tokio::test]
async fn a_dropped_wait_forgets_the_phone() {
    let provider = FakeProvider::new();
    let pending = start(&provider, "steady").await.unwrap();
    let handle = pending.handle().clone();
    let wait = provider.fetch(pending, this_season());
    let _ = tokio::time::timeout(Duration::from_millis(20), wait).await;
    assert!(!provider.approve(&handle), "the phone side is gone");
}

#[tokio::test]
async fn unknown_personas_and_names_are_not_found() {
    let provider = FakeProvider::new();
    for name in [
        "테스트 nobody",
        "steady",
        "테스트steady",
        "김안정(가상)",
        "",
    ] {
        assert_eq!(
            provider
                .start(&identity(name), AuthMethod::Pass)
                .await
                .unwrap_err(),
            ProviderError::NotFound,
            "{name:?}"
        );
    }
}

#[tokio::test]
async fn every_fixture_is_synthetic_and_well_formed() {
    for (key, text) in PERSONAS {
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        let name = value["name"].as_str().unwrap();
        assert!(name.ends_with("(가상)"), "{key}: {name}");
        assert_eq!(value["years"].as_array().unwrap().len(), 3, "{key}");
        FakeProvider::new().with_persona(key, text).unwrap();
    }
}

#[tokio::test]
async fn a_replaced_fixture_changes_only_what_it_changes() {
    let original = PERSONAS.iter().find(|(k, _)| *k == "steady").unwrap().1;
    let edited = original.replacen("48900000", "51900000", 1);
    assert_ne!(original, edited);
    let base = fetch_approved(&FakeProvider::new(), "steady", this_season())
        .await
        .unwrap();
    let provider = FakeProvider::new().with_persona("steady", &edited).unwrap();
    let first = fetch_approved(&provider, "steady", this_season())
        .await
        .unwrap();
    let second = fetch_approved(&provider, "steady", this_season())
        .await
        .unwrap();
    assert_eq!(first, second);
    let (b, f) = (base.years.as_slice(), first.years.as_slice());
    assert_eq!(b[0], f[0]);
    assert_ne!(b[1], f[1]);
    assert_eq!(b[2], f[2]);
}

#[tokio::test]
async fn a_malformed_fixture_is_refused_by_field() {
    let err = FakeProvider::new()
        .with_persona("broken", "{\"name\": \"x(가상)\"}")
        .err()
        .unwrap();
    assert_eq!(err, ProviderError::Malformed { field: "fixture" });
}
