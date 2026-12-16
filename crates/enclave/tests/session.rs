use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use enclave::{
    Answers, AuthMethod, BirthDate, Carrier, CheckKind, Clock, DEFAULT_SESSION_TTL_SECS,
    DisclosureChoice, EnclaveKeys, FakeProvider, Identity, KeyRing, Partner, ProviderError, RoomId,
    Secret, SessionError, SessionId, SessionLimits, SessionSpec, SessionStore, UnixSeconds,
    VerifiedLevel,
};
use engine::{AllowanceToParents, NetAssets, OtherTransfers, PercentileTable, RentByTransfer};

struct TestClock(AtomicI64);

impl TestClock {
    fn new(secs: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(secs)))
    }

    fn set(&self, secs: i64) {
        self.0.store(secs, Ordering::SeqCst);
    }

    fn advance(&self, delta: i64) {
        self.0.fetch_add(delta, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now(&self) -> UnixSeconds {
        UnixSeconds(self.0.load(Ordering::SeqCst))
    }
}

fn table() -> Arc<PercentileTable> {
    let text = include_str!("../../../fixtures/mdis/synthetic-table.json");
    Arc::new(serde_json::from_str(text).unwrap())
}

fn identity(persona: &str) -> Secret<Identity> {
    Secret::new(Identity {
        name: format!("테스트 {persona}"),
        birth_date: BirthDate {
            year: 1994,
            month: 4,
            day: 17,
        },
        phone: "01012345678".into(),
        carrier: Carrier::Kt,
    })
}

const ANSWERS: Answers = Answers {
    allowance_to_parents: AllowanceToParents::None,
    rent_by_transfer: RentByTransfer::From500kTo1m,
    other_transfers: OtherTransfers::None,
};

const START_TS: i64 = 1_797_331_200;

fn spec(partner: Partner, level: VerifiedLevel) -> SessionSpec {
    SessionSpec {
        room_id: RoomId::generate(),
        partner,
        level,
        room_expires_at: UnixSeconds(START_TS + 7 * 86_400),
    }
}

#[tokio::test]
async fn full_session_issues_token_and_subsequent_calls_return_not_found() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock.clone(),
    );
    let ring = KeyRing::single(EnclaveKeys::ephemeral());

    let s = spec(Partner::A, VerifiedLevel::all_checks());
    let (sid, expires_at) = store.create(s.clone()).unwrap();
    assert_eq!(expires_at, UnixSeconds(START_TS + DEFAULT_SESSION_TTL_SECS));

    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    assert!(provider.approve(&handle));
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(150_000_000).unwrap())
        .unwrap();

    let preview = store.finish(&sid).await.unwrap();
    assert!(!preview.requires_disclosure);
    assert!(preview.private_result.failed_checks.is_empty());
    assert_eq!(preview.years_used, 3);

    assert_eq!(
        store.finish(&sid).await.unwrap_err(),
        SessionError::AlreadyFinished
    );

    let (token, header) = store.issue_token(&sid, ring.active()).unwrap();
    assert_eq!(header.room_id, s.room_id);
    assert_eq!(header.partner, Partner::A);
    assert_eq!(header.years_used, 3);
    assert_eq!(header.expires_at, s.room_expires_at);
    assert_eq!(store.active_count(), 0);

    assert_eq!(
        store.set_answers(&sid, ANSWERS, NetAssets::new(150_000_000).unwrap()),
        Err(SessionError::NotFound)
    );
    assert_eq!(
        store.finish(&sid).await.unwrap_err(),
        SessionError::NotFound
    );
    assert_eq!(
        store.issue_token(&sid, ring.active()).unwrap_err(),
        SessionError::NotFound
    );

    let opened = token.open(&ring, clock.now()).unwrap();
    assert_eq!(opened.header, header);
    assert_eq!(opened.disclosure, DisclosureChoice::Hold);
}

#[tokio::test]
async fn unknown_session_is_rejected_on_every_endpoint() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(provider, table(), SessionStore::DEFAULT_LIMITS, clock);
    let keys = EnclaveKeys::ephemeral();
    let unknown = SessionId::generate();

    assert_eq!(
        store
            .start_auth(&unknown, identity("steady"), AuthMethod::Kakao)
            .await
            .unwrap_err(),
        SessionError::NotFound
    );
    assert_eq!(
        store.set_answers(&unknown, ANSWERS, NetAssets::new(0).unwrap()),
        Err(SessionError::NotFound)
    );
    assert_eq!(
        store.finish(&unknown).await.unwrap_err(),
        SessionError::NotFound
    );
    assert_eq!(
        store.set_disclosure(&unknown, DisclosureChoice::Disclose),
        Err(SessionError::NotFound)
    );
    assert_eq!(
        store.issue_token(&unknown, &keys).unwrap_err(),
        SessionError::NotFound
    );
}

#[tokio::test]
async fn session_expires_after_ten_minutes_and_is_removed() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock.clone(),
    );
    let keys = EnclaveKeys::ephemeral();

    let (sid, expires_at) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    clock.set(expires_at.0);
    assert_eq!(
        store.set_answers(&sid, ANSWERS, NetAssets::new(0).unwrap()),
        Err(SessionError::Expired)
    );
    assert_eq!(store.active_count(), 0);
    assert_eq!(
        store.issue_token(&sid, &keys).unwrap_err(),
        SessionError::NotFound
    );
}

#[tokio::test]
async fn finish_rejects_session_that_expires_while_awaiting_approval() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = Arc::new(SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionLimits {
            session_ttl_secs: 60,
            max_sessions: 16,
        },
        clock.clone(),
    ));

    let (sid, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(100_000_000).unwrap())
        .unwrap();

    let store_task = store.clone();
    let sid_task = sid.clone();
    let task = tokio::spawn(async move { store_task.finish(&sid_task).await });

    tokio::time::sleep(Duration::from_millis(20)).await;
    clock.advance(61);
    assert!(provider.approve(&handle));

    assert_eq!(task.await.unwrap().unwrap_err(), SessionError::Expired);
    assert_eq!(store.active_count(), 0);
}

#[tokio::test]
async fn concurrent_second_finish_is_rejected_while_first_waits() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = Arc::new(SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock,
    ));

    let (sid, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(100_000_000).unwrap())
        .unwrap();

    let store_first = store.clone();
    let sid_first = sid.clone();
    let first = tokio::spawn(async move { store_first.finish(&sid_first).await });

    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        store.finish(&sid).await.unwrap_err(),
        SessionError::AlreadyFinished
    );

    assert!(provider.approve(&handle));
    let preview = first.await.unwrap().unwrap();
    assert_eq!(preview.years_used, 3);
}

#[tokio::test]
async fn flagged_session_requires_explicit_disclosure_before_token() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock.clone(),
    );
    let ring = KeyRing::single(EnclaveKeys::ephemeral());

    let (sid, _) = store
        .create(spec(Partner::B, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("local-tax"), AuthMethod::Pass)
        .await
        .unwrap();
    assert!(provider.approve(&handle));
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(150_000_000).unwrap())
        .unwrap();

    let preview = store.finish(&sid).await.unwrap();
    assert!(preview.requires_disclosure);
    assert_eq!(
        preview.private_result.failed_checks,
        vec![CheckKind::LocalTax]
    );

    assert_eq!(
        store.issue_token(&sid, ring.active()).unwrap_err(),
        SessionError::DisclosureRequired
    );

    store
        .set_disclosure(&sid, DisclosureChoice::Disclose)
        .unwrap();
    let (token, _) = store.issue_token(&sid, ring.active()).unwrap();
    let opened = token.open(&ring, clock.now()).unwrap();
    assert_eq!(opened.disclosure, DisclosureChoice::Disclose);
}

#[tokio::test]
async fn clean_session_refuses_disclosure() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock,
    );

    let (sid, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    assert!(provider.approve(&handle));
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(100_000_000).unwrap())
        .unwrap();
    store.finish(&sid).await.unwrap();

    assert_eq!(
        store.set_disclosure(&sid, DisclosureChoice::Disclose),
        Err(SessionError::NotFlagged)
    );
}

#[tokio::test]
async fn subset_level_masks_unrequested_checks() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock.clone(),
    );
    let ring = KeyRing::single(EnclaveKeys::ephemeral());

    let subset = VerifiedLevel::with_checks([CheckKind::NationalTax, CheckKind::HealthInsurance]);
    let (sid, _) = store.create(spec(Partner::B, subset.clone())).unwrap();
    let handle = store
        .start_auth(&sid, identity("local-tax"), AuthMethod::Kakao)
        .await
        .unwrap();
    assert!(provider.approve(&handle));
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(100_000_000).unwrap())
        .unwrap();

    let preview = store.finish(&sid).await.unwrap();
    assert!(!preview.requires_disclosure);
    assert!(preview.private_result.failed_checks.is_empty());

    let (token, header) = store.issue_token(&sid, ring.active()).unwrap();
    assert_eq!(header.level, subset);
    let opened = token.open(&ring, clock.now()).unwrap();
    assert_eq!(
        opened.input.as_verified().arrears.local_tax,
        enclave::Check::NotChecked
    );
}

#[tokio::test]
async fn capacity_limit_evicts_expired_sessions_even_after_clock_step_back() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS + 1000);
    let store = SessionStore::with_clock(
        provider,
        table(),
        SessionLimits {
            session_ttl_secs: 60,
            max_sessions: 2,
        },
        clock.clone(),
    );

    let (sid1, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    clock.set(START_TS);
    let _ = store.set_answers(&sid1, ANSWERS, NetAssets::new(0).unwrap());
    store
        .create(spec(Partner::B, VerifiedLevel::all_checks()))
        .unwrap();
    assert_eq!(
        store
            .create(spec(Partner::A, VerifiedLevel::all_checks()))
            .unwrap_err(),
        SessionError::CapacityReached
    );

    clock.set(START_TS + 61);
    store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    assert_eq!(store.active_count(), 2);
}

#[tokio::test]
async fn cancelled_provider_removes_session_and_returns_code() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock,
    );

    let (sid, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    assert!(provider.cancel(&handle));
    store
        .set_answers(&sid, ANSWERS, NetAssets::new(100_000_000).unwrap())
        .unwrap();

    assert_eq!(
        store.finish(&sid).await.unwrap_err(),
        SessionError::Provider(ProviderError::Cancelled)
    );
    assert_eq!(store.active_count(), 0);
}

#[tokio::test]
async fn evict_expired_drops_abandoned_sessions_below_capacity() {
    let provider = Arc::new(FakeProvider::new());
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionStore::DEFAULT_LIMITS,
        clock.clone(),
    );
    let keys = EnclaveKeys::ephemeral();

    let (sid_collecting, expires_at) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle_collecting = store
        .start_auth(&sid_collecting, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();
    assert!(provider.approve(&handle_collecting));
    store
        .set_answers(
            &sid_collecting,
            ANSWERS,
            NetAssets::new(120_000_000).unwrap(),
        )
        .unwrap();

    let (sid_ready, _) = store
        .create(spec(Partner::B, VerifiedLevel::all_checks()))
        .unwrap();
    let handle_ready = store
        .start_auth(&sid_ready, identity("steady"), AuthMethod::Pass)
        .await
        .unwrap();
    assert!(provider.approve(&handle_ready));
    store
        .set_answers(&sid_ready, ANSWERS, NetAssets::new(150_000_000).unwrap())
        .unwrap();
    let preview_ready = store.finish(&sid_ready).await.unwrap();
    assert!(!preview_ready.requires_disclosure);

    let (sid_flagged, _) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle_flagged = store
        .start_auth(&sid_flagged, identity("local-tax"), AuthMethod::Naver)
        .await
        .unwrap();
    assert!(provider.approve(&handle_flagged));
    store
        .set_answers(&sid_flagged, ANSWERS, NetAssets::new(150_000_000).unwrap())
        .unwrap();
    let preview_flagged = store.finish(&sid_flagged).await.unwrap();
    assert!(preview_flagged.requires_disclosure);

    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(store.active_count(), 3);
    assert_eq!(store.evict_expired(), 0);
    assert_eq!(store.active_count(), 3);

    clock.set(expires_at.0);
    assert_eq!(store.evict_expired(), 3);
    assert_eq!(store.active_count(), 0);

    assert_eq!(
        store.finish(&sid_collecting).await.unwrap_err(),
        SessionError::NotFound
    );
    assert_eq!(
        store.issue_token(&sid_ready, &keys).unwrap_err(),
        SessionError::NotFound
    );
    assert_eq!(
        store.set_disclosure(&sid_flagged, DisclosureChoice::Hold),
        Err(SessionError::NotFound)
    );
}

#[tokio::test]
async fn abandoned_background_fetch_stops_at_session_expiry() {
    let provider = Arc::new(FakeProvider::new().with_timeout(Duration::from_secs(3600)));
    let clock = TestClock::new(START_TS);
    let store = SessionStore::with_clock(
        provider.clone(),
        table(),
        SessionLimits {
            session_ttl_secs: 1,
            max_sessions: 16,
        },
        clock.clone(),
    );

    let (sid, expires_at) = store
        .create(spec(Partner::A, VerifiedLevel::all_checks()))
        .unwrap();
    let handle = store
        .start_auth(&sid, identity("steady"), AuthMethod::Kakao)
        .await
        .unwrap();

    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        !provider.approve(&handle),
        "provider fetch should have timed out and dropped handle at session expiry"
    );

    clock.set(expires_at.0);
    assert_eq!(store.evict_expired(), 1);
    assert_eq!(store.active_count(), 0);
}
