use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use enclave::{
    Arrears, AttestationError, AttestationNonce, AttestationPolicy, Check, CheckKind, CoarseError,
    CoarseInput, CombineError, DEFAULT_REPORT_TTL_SECS, DisclosureChoice, Disclosures, EnclaveKeys,
    KeyRing, Partner, PartnerHeader, PartnerToken, ReportOutcome, ReportPayload, ReportToken,
    RoomId, TOKEN_VERSION, TokenError, UnixSeconds, VerifiedInput, VerifiedLevel, YearFigures,
    Years, combine, refresh, verify_attestation,
};
use engine::{
    AllowanceToParents, BirthYear, NetAssets, OtherTransfers, PercentileTable, RentByTransfer, Sex,
    verified_report,
};
use serde_json::Value;

fn table() -> PercentileTable {
    let text = include_str!("../../../fixtures/mdis/synthetic-table.json");
    serde_json::from_str(text).unwrap()
}

fn verified_input(
    years: Vec<(i64, i64, i64)>,
    net_assets: i64,
    sex: Sex,
    birth_year: i64,
    arrears: Arrears,
) -> VerifiedInput {
    let figs = years
        .into_iter()
        .map(|(y, th, sp)| YearFigures::new(y, th, sp).unwrap())
        .collect();
    VerifiedInput {
        years: Years::new(figs).unwrap(),
        net_assets: NetAssets::new(net_assets).unwrap(),
        sex,
        birth_year: BirthYear::new(birth_year).unwrap(),
        allowance_to_parents: AllowanceToParents::Under300k,
        rent_by_transfer: RentByTransfer::From500kTo1m,
        other_transfers: OtherTransfers::None,
        arrears,
    }
}

const ALL_CLEAR: Arrears = Arrears {
    national_tax: Check::Clear,
    local_tax: Check::Clear,
    health_insurance: Check::Clear,
};

fn now() -> UnixSeconds {
    UnixSeconds(1_797_331_200)
}

fn mint_token(
    keys: &EnclaveKeys,
    room_id: RoomId,
    partner: Partner,
    level: VerifiedLevel,
    input: VerifiedInput,
    disclosure: DisclosureChoice,
) -> PartnerToken {
    let coarse = CoarseInput::from_verified(input, &level.checks).unwrap();
    let header = PartnerHeader {
        version: TOKEN_VERSION,
        room_id,
        partner,
        level,
        years_used: coarse.years_used(),
        issued_at: now(),
        expires_at: UnixSeconds(now().0 + 7 * 86_400),
    };
    PartnerToken::seal(keys, &header, &coarse, disclosure).unwrap()
}

fn decode_outer_json(raw: &str) -> Value {
    let bytes = URL_SAFE_NO_PAD.decode(raw.as_bytes()).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn encode_outer_json(val: &Value) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(val).unwrap())
}

#[test]
fn changed_header_byte_fails_signature_and_never_opens() {
    let keys = EnclaveKeys::ephemeral();
    let ring = KeyRing::single(keys);
    let room_id = RoomId::generate();
    let token = mint_token(
        ring.active(),
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![
                (2023, 42_123_456, 18_765_432),
                (2024, 44_000_000, 19_000_000),
                (2025, 45_000_000, 20_000_000),
            ],
            180_000_000,
            Sex::Female,
            1994,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );

    let mut env = decode_outer_json(token.as_str());
    let mut h_bytes = URL_SAFE_NO_PAD
        .decode(env["h"].as_str().unwrap().as_bytes())
        .unwrap();
    let mut h_str = String::from_utf8(h_bytes.clone()).unwrap();
    let other_room = RoomId::generate();
    h_str = h_str.replace(&room_id.to_hyphenated(), &other_room.to_hyphenated());
    h_bytes = h_str.into_bytes();
    env["h"] = Value::String(URL_SAFE_NO_PAD.encode(&h_bytes));

    let tampered = PartnerToken::from_wire(encode_outer_json(&env));
    assert_eq!(
        tampered.verify_header(&ring.active().pinned(), now()),
        Err(TokenError::InvalidSignature)
    );
    assert_eq!(
        tampered.open(&ring, now()).unwrap_err(),
        TokenError::InvalidSignature
    );
}

#[test]
fn changed_body_byte_and_nonce_byte_fail() {
    let keys = EnclaveKeys::ephemeral();
    let ring = KeyRing::single(keys);
    let token = mint_token(
        ring.active(),
        RoomId::generate(),
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );

    let mut env = decode_outer_json(token.as_str());
    let mut c_bytes = URL_SAFE_NO_PAD
        .decode(env["c"].as_str().unwrap().as_bytes())
        .unwrap();
    c_bytes[0] ^= 0x01;
    env["c"] = Value::String(URL_SAFE_NO_PAD.encode(&c_bytes));
    let bad_body = PartnerToken::from_wire(encode_outer_json(&env));
    assert_eq!(
        bad_body.open(&ring, now()).unwrap_err(),
        TokenError::InvalidSignature
    );

    let mut env = decode_outer_json(token.as_str());
    let mut n_bytes = URL_SAFE_NO_PAD
        .decode(env["n"].as_str().unwrap().as_bytes())
        .unwrap();
    n_bytes[0] ^= 0x80;
    env["n"] = Value::String(URL_SAFE_NO_PAD.encode(&n_bytes));
    let bad_nonce = PartnerToken::from_wire(encode_outer_json(&env));
    assert_eq!(
        bad_nonce.open(&ring, now()).unwrap_err(),
        TokenError::InvalidSignature
    );
}

#[test]
fn body_moved_to_another_rooms_header_fails_aad_and_signature() {
    let keys = EnclaveKeys::ephemeral();
    let ring = KeyRing::single(keys);
    let room_x = RoomId::generate();
    let room_y = RoomId::generate();
    let tok_x = mint_token(
        ring.active(),
        room_x,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let tok_y = mint_token(
        ring.active(),
        room_y,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 60_000_000, 20_000_000)],
            200_000_000,
            Sex::Female,
            1994,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );

    let env_x = decode_outer_json(tok_x.as_str());
    let mut env_y = decode_outer_json(tok_y.as_str());
    env_y["n"] = env_x["n"].clone();
    env_y["c"] = env_x["c"].clone();
    let spliced = PartnerToken::from_wire(encode_outer_json(&env_y));
    assert_eq!(
        spliced.open(&ring, now()).unwrap_err(),
        TokenError::InvalidSignature
    );

    // Even if an attacker could re-sign room Y's header with room X's ciphertext, AES-GCM AAD
    // binds the ciphertext to room X's header bytes.
    let key_file = serde_json::json!({
        "signing_key": "11".repeat(32),
        "sealing_key": "22".repeat(32),
    });
    let fixed_keys = EnclaveKeys::from_json_bytes(&serde_json::to_vec(&key_file).unwrap()).unwrap();
    let fixed_ring = KeyRing::single(fixed_keys);
    let tx = mint_token(
        fixed_ring.active(),
        room_x,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let ty = mint_token(
        fixed_ring.active(),
        room_y,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 60_000_000, 20_000_000)],
            200_000_000,
            Sex::Female,
            1994,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let ex = decode_outer_json(tx.as_str());
    let mut ey = decode_outer_json(ty.as_str());
    let h_y = URL_SAFE_NO_PAD
        .decode(ey["h"].as_str().unwrap().as_bytes())
        .unwrap();
    let n_x = URL_SAFE_NO_PAD
        .decode(ex["n"].as_str().unwrap().as_bytes())
        .unwrap();
    let c_x = URL_SAFE_NO_PAD
        .decode(ex["c"].as_str().unwrap().as_bytes())
        .unwrap();
    let mut preimage = Vec::new();
    preimage.extend_from_slice(b"verifyco:partner-token:v1\0");
    preimage.extend_from_slice(fixed_ring.active().key_id().as_bytes());
    preimage.extend_from_slice(&(h_y.len() as u32).to_be_bytes());
    preimage.extend_from_slice(&h_y);
    preimage.extend_from_slice(&n_x);
    preimage.extend_from_slice(&(c_x.len() as u32).to_be_bytes());
    preimage.extend_from_slice(&c_x);
    use ed25519_dalek::{Signer, SigningKey};
    let sk = SigningKey::from_bytes(&[0x11u8; 32]);
    let sig = sk.sign(&preimage).to_bytes();
    ey["n"] = ex["n"].clone();
    ey["c"] = ex["c"].clone();
    ey["s"] = Value::String(URL_SAFE_NO_PAD.encode(sig));
    let forged = PartnerToken::from_wire(encode_outer_json(&ey));
    assert_eq!(
        forged.open(&fixed_ring, now()).unwrap_err(),
        TokenError::DecryptFailed
    );
}

#[test]
fn ephemeral_restart_gives_unknown_key_and_file_keys_survive_restart() {
    let room_id = RoomId::generate();
    let ring1 = KeyRing::single(EnclaveKeys::ephemeral());
    let ring2 = KeyRing::single(EnclaveKeys::ephemeral());
    let token = mint_token(
        ring1.active(),
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    assert_eq!(
        token.open(&ring2, now()).unwrap_err(),
        TokenError::UnknownKey
    );

    let key_json = serde_json::to_vec(&serde_json::json!({
        "signing_key": "aa".repeat(32),
        "sealing_key": "bb".repeat(32),
    }))
    .unwrap();
    let boot1 = KeyRing::single(EnclaveKeys::from_json_bytes(&key_json).unwrap());
    let boot2 = KeyRing::single(EnclaveKeys::from_json_bytes(&key_json).unwrap());
    let persistent = mint_token(
        boot1.active(),
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let opened = persistent.open(&boot2, now()).unwrap();
    assert_eq!(opened.header.room_id, room_id);
}

#[test]
fn coarsening_matches_engine_verified_report_across_every_flow_edge() {
    let t = table();
    let edges_man: [i64; 12] = [
        100, 200, 300, 400, 500, 600, 700, 800, 900, 1000, 1500, 2000,
    ];
    let partner_b = verified_input(
        vec![
            (2023, 45_111_111, 17_222_222),
            (2024, 52_333_333, 19_444_444),
            (2025, 58_555_555, 21_666_666),
        ],
        150_000_000,
        Sex::Male,
        1991,
        ALL_CLEAR,
    );
    let checks: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    let coarse_b = CoarseInput::from_verified(partner_b.clone(), &checks).unwrap();

    for edge in edges_man {
        for delta in [-1_i64, 0, 1] {
            let annual = (edge * 10_000 * 12 + delta).max(0);
            let raw_a = verified_input(
                vec![
                    (2023, annual, (annual / 2).max(0)),
                    (2024, annual, (annual / 3).max(0)),
                    (2025, annual, (annual / 4).max(0)),
                ],
                125_000_000,
                Sex::Female,
                1994,
                ALL_CLEAR,
            );
            let coarse_a = CoarseInput::from_verified(raw_a.clone(), &checks).unwrap();
            let direct = verified_report(&raw_a, &partner_b, &t).unwrap();
            let from_coarse =
                verified_report(coarse_a.as_verified(), coarse_b.as_verified(), &t).unwrap();
            assert_eq!(direct, from_coarse, "edge={edge} delta={delta}");
        }
    }

    let raw_value = 43_365_500_i64;
    let raw = verified_input(
        vec![(2025, raw_value, 18_300_000)],
        125_000_000,
        Sex::Female,
        1994,
        ALL_CLEAR,
    );
    let coarse = CoarseInput::from_verified(raw, &checks).unwrap();
    assert_ne!(
        coarse.as_verified().years.as_slice()[0]
            .take_home_annual()
            .won()
            .0,
        raw_value
    );
}

#[test]
fn combine_enforces_symmetry_holds_flagged_and_refresh_rejects_held() {
    let t = table();
    let ring = KeyRing::single(EnclaveKeys::ephemeral());
    let room_id = RoomId::generate();
    let a_in = verified_input(
        vec![
            (2023, 42_000_000, 18_000_000),
            (2024, 43_000_000, 18_000_000),
            (2025, 44_000_000, 18_000_000),
        ],
        150_000_000,
        Sex::Female,
        1994,
        ALL_CLEAR,
    );
    let b_flagged = verified_input(
        vec![
            (2023, 50_000_000, 20_000_000),
            (2024, 55_000_000, 21_000_000),
            (2025, 60_000_000, 22_000_000),
        ],
        190_000_000,
        Sex::Male,
        1992,
        Arrears {
            local_tax: Check::Found,
            ..ALL_CLEAR
        },
    );

    let tok_a = mint_token(
        ring.active(),
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        a_in.clone(),
        DisclosureChoice::Hold,
    );
    let tok_b_hold = mint_token(
        ring.active(),
        room_id,
        Partner::B,
        VerifiedLevel::all_checks(),
        b_flagged.clone(),
        DisclosureChoice::Hold,
    );

    let other_room_tok = mint_token(
        ring.active(),
        RoomId::generate(),
        Partner::B,
        VerifiedLevel::all_checks(),
        b_flagged.clone(),
        DisclosureChoice::Hold,
    );
    assert_eq!(
        combine(
            &ring,
            &t,
            &tok_a,
            &other_room_tok,
            Disclosures::NONE,
            DEFAULT_REPORT_TTL_SECS,
            now(),
        )
        .unwrap_err(),
        CombineError::RoomMismatch
    );
    assert_eq!(
        combine(
            &ring,
            &t,
            &tok_a,
            &tok_a,
            Disclosures::NONE,
            DEFAULT_REPORT_TTL_SECS,
            now(),
        )
        .unwrap_err(),
        CombineError::SamePartner
    );
    let two_checks =
        VerifiedLevel::with_checks([CheckKind::NationalTax, CheckKind::HealthInsurance]);
    let tok_b_subset = mint_token(
        ring.active(),
        room_id,
        Partner::B,
        two_checks,
        b_flagged.clone(),
        DisclosureChoice::Hold,
    );
    assert_eq!(
        combine(
            &ring,
            &t,
            &tok_a,
            &tok_b_subset,
            Disclosures::NONE,
            DEFAULT_REPORT_TTL_SECS,
            now(),
        )
        .unwrap_err(),
        CombineError::LevelMismatch
    );

    let held_out = combine(
        &ring,
        &t,
        &tok_a,
        &tok_b_hold,
        Disclosures::NONE,
        DEFAULT_REPORT_TTL_SECS,
        now(),
    )
    .unwrap();
    assert!(held_out.held);
    assert_eq!(held_out.flagged, vec![Partner::B]);
    assert!(held_out.private_a.failed_checks.is_empty());
    assert_eq!(held_out.private_b.failed_checks, vec![CheckKind::LocalTax]);
    assert_eq!(
        refresh(
            &ring,
            &held_out.report_token,
            DEFAULT_REPORT_TTL_SECS,
            UnixSeconds(now().0 + 10),
        )
        .unwrap_err(),
        CombineError::HeldNotRefreshable
    );

    assert_eq!(
        combine(
            &ring,
            &t,
            &tok_a,
            &tok_b_hold,
            Disclosures { a: true, b: false },
            DEFAULT_REPORT_TTL_SECS,
            now(),
        )
        .unwrap_err(),
        CombineError::NotFlagged
    );

    let open_out = combine(
        &ring,
        &t,
        &tok_a,
        &tok_b_hold,
        Disclosures { a: false, b: true },
        60,
        now(),
    )
    .unwrap();
    assert!(!open_out.held);
    let pinned = ring.active().pinned();
    let payload = open_out.report_token.verify(&pinned, now()).unwrap();
    match payload.outcome {
        ReportOutcome::Open {
            ref report,
            ref disclosed_checks,
            ref plan,
        } => {
            assert_eq!(disclosed_checks, &[CheckKind::LocalTax]);
            assert!(!report.clean_pass.as_ref().unwrap().all_clear);
            assert!(plan.is_some());
        }
        ReportOutcome::Held => panic!("expected open report"),
    }

    let later = UnixSeconds(now().0 + 120);
    assert_eq!(
        open_out.report_token.verify(&pinned, later),
        Err(TokenError::Expired)
    );
    let refreshed = refresh(&ring, &open_out.report_token, 60, later).unwrap();
    let refreshed_payload = refreshed.verify(&pinned, later).unwrap();
    assert_eq!(refreshed_payload.room_id, room_id);
    assert_eq!(refreshed_payload.expires_at, UnixSeconds(later.0 + 60));
}

#[test]
fn all_clear_report_token_has_no_private_or_partner_fields() {
    let t = table();
    let ring = KeyRing::single(EnclaveKeys::ephemeral());
    let room_id = RoomId::generate();
    let tok_a = mint_token(
        ring.active(),
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![
                (2023, 42_000_000, 18_000_000),
                (2024, 43_000_000, 18_000_000),
                (2025, 44_000_000, 18_000_000),
            ],
            150_000_000,
            Sex::Female,
            1994,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let tok_b = mint_token(
        ring.active(),
        room_id,
        Partner::B,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![
                (2023, 50_000_000, 20_000_000),
                (2024, 55_000_000, 21_000_000),
                (2025, 60_000_000, 22_000_000),
            ],
            190_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let out = combine(
        &ring,
        &t,
        &tok_a,
        &tok_b,
        Disclosures::NONE,
        DEFAULT_REPORT_TTL_SECS,
        now(),
    )
    .unwrap();
    let env = decode_outer_json(out.report_token.as_str());
    let p_bytes = URL_SAFE_NO_PAD
        .decode(env["p"].as_str().unwrap().as_bytes())
        .unwrap();
    let payload_str = String::from_utf8(p_bytes).unwrap();
    for forbidden in [
        "net_assets",
        "birth_year",
        "take_home",
        "spending",
        "partner",
        "disclosed_checks",
        "failed_checks",
        "1994",
        "1992",
        "150000000",
        "190000000",
        "2023",
        "2024",
        "2025",
    ] {
        assert!(
            !payload_str.contains(forbidden),
            "{forbidden} in {payload_str}"
        );
    }
    let decoded: ReportPayload = serde_json::from_str(&payload_str).unwrap();
    assert_eq!(decoded.room_id, room_id);
}

#[test]
fn missing_required_check_fails_coarse_input() {
    let input = verified_input(
        vec![(2025, 48_000_000, 18_000_000)],
        120_000_000,
        Sex::Male,
        1992,
        Arrears {
            local_tax: Check::NotChecked,
            ..ALL_CLEAR
        },
    );
    let all: BTreeSet<CheckKind> = CheckKind::ALL.into_iter().collect();
    assert_eq!(
        CoarseInput::from_verified(input, &all).unwrap_err(),
        CoarseError::MissingRequiredCheck(CheckKind::LocalTax)
    );
}

#[test]
fn local_attestation_verifies_nonce_signature_and_policy() {
    let keys = EnclaveKeys::ephemeral();
    let nonce = AttestationNonce::generate();
    let doc = keys.attest_local(&nonce, now());

    let pinned = verify_attestation(&doc, &AttestationPolicy::Local, &nonce).unwrap();
    assert_eq!(pinned.key_id(), keys.key_id());

    let other_nonce = AttestationNonce::generate();
    assert_eq!(
        verify_attestation(&doc, &AttestationPolicy::Local, &other_nonce),
        Err(AttestationError::NonceMismatch)
    );
    assert_eq!(
        verify_attestation(&doc, &AttestationPolicy::Nitro(None), &nonce),
        Err(AttestationError::PolicyMismatch)
    );

    let mut tampered = serde_json::to_value(&doc).unwrap();
    tampered["issued_at"] = Value::from(now().0 + 1);
    let bad_doc = serde_json::from_value(tampered).unwrap();
    assert_eq!(
        verify_attestation(&bad_doc, &AttestationPolicy::Local, &nonce),
        Err(AttestationError::InvalidSignature)
    );
}

#[test]
fn report_token_rejects_partner_token_and_vice_versa() {
    let keys = EnclaveKeys::ephemeral();
    let room_id = RoomId::generate();
    let tok = mint_token(
        &keys,
        room_id,
        Partner::A,
        VerifiedLevel::all_checks(),
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        DisclosureChoice::Hold,
    );
    let wrong = ReportToken::from_wire(tok.as_str().to_owned());
    assert_eq!(
        wrong.verify(&keys.pinned(), now()).unwrap_err().code(),
        "invalid_token"
    );

    let mut env = decode_outer_json(tok.as_str());
    env["k"] = Value::String("v1:report".into());
    let bad_kind = PartnerToken::from_wire(encode_outer_json(&env));
    assert_eq!(
        bad_kind.verify_header(&keys.pinned(), now()),
        Err(TokenError::WrongKind)
    );
}

#[test]
fn inverted_timestamps_and_unverified_modules_are_refused() {
    let keys = EnclaveKeys::ephemeral();
    let level = VerifiedLevel::all_checks();
    let coarse = CoarseInput::from_verified(
        verified_input(
            vec![(2025, 48_000_000, 18_000_000)],
            120_000_000,
            Sex::Male,
            1992,
            ALL_CLEAR,
        ),
        &level.checks,
    )
    .unwrap();
    let inverted_header = PartnerHeader {
        version: TOKEN_VERSION,
        room_id: RoomId::generate(),
        partner: Partner::A,
        level: level.clone(),
        years_used: 1,
        issued_at: UnixSeconds(now().0 + 100),
        expires_at: UnixSeconds(now().0 + 100),
    };
    assert_eq!(
        PartnerToken::seal(&keys, &inverted_header, &coarse, DisclosureChoice::Hold),
        Err(TokenError::Malformed)
    );

    let inverted_report = ReportPayload {
        version: TOKEN_VERSION,
        room_id: RoomId::generate(),
        level,
        outcome: ReportOutcome::Held,
        issued_at: UnixSeconds(now().0 + 50),
        expires_at: UnixSeconds(now().0 + 10),
    };
    assert_eq!(
        ReportToken::sign(&keys, &inverted_report),
        Err(TokenError::Malformed)
    );

    let with_module = serde_json::json!({
        "base": "VERIFIED",
        "checks": ["national_tax"],
        "modules": ["credit_score"]
    });
    assert!(serde_json::from_value::<VerifiedLevel>(with_module).is_err());
}

#[test]
fn combine_reports_in_token_disclosed_only_when_held() {
    let keys = EnclaveKeys::ephemeral();
    let ring = KeyRing::single(keys);
    let table = table();
    let room_id = RoomId::generate();
    let level = VerifiedLevel::all_checks();

    let a_arrears = Arrears {
        national_tax: Check::Found,
        ..ALL_CLEAR
    };
    let b_arrears = Arrears {
        health_insurance: Check::Found,
        ..ALL_CLEAR
    };
    let a_input = verified_input(
        vec![(2025, 48_000_000, 18_000_000)],
        120_000_000,
        Sex::Male,
        1992,
        a_arrears,
    );
    let b_input = verified_input(
        vec![(2025, 42_000_000, 16_000_000)],
        100_000_000,
        Sex::Female,
        1994,
        b_arrears,
    );

    let tok_a_disclose = mint_token(
        ring.active(),
        room_id,
        Partner::A,
        level.clone(),
        a_input.clone(),
        DisclosureChoice::Disclose,
    );
    let tok_b_hold = mint_token(
        ring.active(),
        room_id,
        Partner::B,
        level.clone(),
        b_input.clone(),
        DisclosureChoice::Hold,
    );
    let out_a = combine(
        &ring,
        &table,
        &tok_a_disclose,
        &tok_b_hold,
        Disclosures::NONE,
        DEFAULT_REPORT_TTL_SECS,
        now(),
    )
    .unwrap();
    assert!(out_a.held);
    assert_eq!(out_a.flagged, vec![Partner::A, Partner::B]);
    assert_eq!(out_a.disclosed, vec![Partner::A]);
    let report_env = decode_outer_json(out_a.report_token.as_str());
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(report_env["p"].as_str().unwrap())
        .unwrap();
    let payload_str = std::str::from_utf8(&payload_bytes).unwrap();
    assert!(!payload_str.contains("disclosed"));

    let tok_a_hold = mint_token(
        ring.active(),
        room_id,
        Partner::A,
        level.clone(),
        a_input,
        DisclosureChoice::Hold,
    );
    let tok_b_disclose = mint_token(
        ring.active(),
        room_id,
        Partner::B,
        level,
        b_input,
        DisclosureChoice::Disclose,
    );
    let out_b = combine(
        &ring,
        &table,
        &tok_a_hold,
        &tok_b_disclose,
        Disclosures::NONE,
        DEFAULT_REPORT_TTL_SECS,
        now(),
    )
    .unwrap();
    assert!(out_b.held);
    assert_eq!(out_b.flagged, vec![Partner::A, Partner::B]);
    assert_eq!(out_b.disclosed, vec![Partner::B]);

    let out_open = combine(
        &ring,
        &table,
        &tok_a_disclose,
        &tok_b_disclose,
        Disclosures::NONE,
        DEFAULT_REPORT_TTL_SECS,
        now(),
    )
    .unwrap();
    assert!(!out_open.held);
    assert!(out_open.disclosed.is_empty());
    let open_json = serde_json::to_value(&out_open).unwrap();
    assert!(open_json.get("disclosed").is_none());
}
