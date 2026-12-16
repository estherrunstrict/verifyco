//! The room state machine. Pure: no clock, no database, no input values.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use enclave::Disclosures;
use engine::CheckKind;
use time::{Duration, OffsetDateTime};

pub const ROOM_TTL: Duration = Duration::days(7);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomStatus {
    PendingPayment,
    Created,
    WaitingForPartner,
    Held,
    Opened,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Partner {
    A,
    B,
}

impl Partner {
    pub fn other(self) -> Self {
        match self {
            Partner::A => Partner::B,
            Partner::B => Partner::A,
        }
    }

    pub fn to_enclave(self) -> enclave::Partner {
        match self {
            Partner::A => enclave::Partner::A,
            Partner::B => enclave::Partner::B,
        }
    }

    pub fn from_enclave(partner: enclave::Partner) -> Self {
        match partner {
            enclave::Partner::A => Partner::A,
            enclave::Partner::B => Partner::B,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseLevel {
    SelfTyped,
    Verified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Module {
    #[cfg(test)]
    TestOnly,
}

pub fn parse_check_kind(raw: &str) -> Result<CheckKind, String> {
    match raw {
        "national_tax" => Ok(CheckKind::NationalTax),
        "local_tax" => Ok(CheckKind::LocalTax),
        "health_insurance" => Ok(CheckKind::HealthInsurance),
        other => Err(format!(
            "{other:?} is not one of [national_tax, local_tax, health_insurance]"
        )),
    }
}

pub fn check_kind_str(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::NationalTax => "national_tax",
        CheckKind::LocalTax => "local_tax",
        CheckKind::HealthInsurance => "health_insurance",
    }
}

pub fn check_kind_label(kind: CheckKind) -> &'static str {
    match kind {
        CheckKind::NationalTax => "국세 체납",
        CheckKind::LocalTax => "지방세 체납",
        CheckKind::HealthInsurance => "건강보험료 체납",
    }
}

/// The level a room asks of both partners (brief decision 6). Fixed at creation; every submit
/// and re-verify must match its base, checks, and modules exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationLevel {
    pub base: BaseLevel,
    pub checks: BTreeSet<CheckKind>,
    pub modules: BTreeSet<Module>,
}

impl VerificationLevel {
    pub fn self_typed() -> Self {
        Self {
            base: BaseLevel::SelfTyped,
            checks: BTreeSet::new(),
            modules: BTreeSet::new(),
        }
    }

    pub fn verified(checks: impl IntoIterator<Item = CheckKind>) -> Self {
        Self {
            base: BaseLevel::Verified,
            checks: checks.into_iter().collect(),
            modules: BTreeSet::new(),
        }
    }

    pub fn verified_all_checks() -> Self {
        Self::verified(CheckKind::ALL)
    }

    /// Clean Pass check names in canonical report order, as stored in `rooms.checks`.
    pub fn check_names(&self) -> Vec<&'static str> {
        CheckKind::ALL
            .into_iter()
            .filter(|k| self.checks.contains(k))
            .map(check_kind_str)
            .collect()
    }

    pub fn module_names(&self) -> Vec<&'static str> {
        self.modules.iter().map(|m| m.as_str()).collect()
    }

    pub fn from_names(base: &str, modules: &[String]) -> Result<Self, String> {
        Self::from_parts(base, &[], modules)
    }

    pub fn from_parts(base: &str, checks: &[String], modules: &[String]) -> Result<Self, String> {
        let base: BaseLevel = base.parse()?;
        let checks: BTreeSet<CheckKind> = checks
            .iter()
            .map(|c| parse_check_kind(c))
            .collect::<Result<_, _>>()?;
        if base == BaseLevel::SelfTyped && !checks.is_empty() {
            return Err("SELF_TYPED level cannot include Clean Pass checks".into());
        }
        let modules: BTreeSet<Module> = modules
            .iter()
            .map(|m| m.parse())
            .collect::<Result<_, _>>()?;
        Ok(Self {
            base,
            checks,
            modules,
        })
    }

    pub fn from_enclave(level: &enclave::VerifiedLevel) -> Self {
        Self {
            base: BaseLevel::Verified,
            checks: level.checks.clone(),
            modules: BTreeSet::new(),
        }
    }

    pub fn to_enclave(&self) -> Option<enclave::VerifiedLevel> {
        if self.base != BaseLevel::Verified || !self.modules.is_empty() {
            return None;
        }
        Some(enclave::VerifiedLevel::with_checks(
            self.checks.iter().copied(),
        ))
    }
}

impl fmt::Display for VerificationLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.base.as_str())?;
        if !self.checks.is_empty() {
            write!(f, "({})", self.check_names().join(","))?;
        }
        for module in &self.modules {
            write!(f, "+{module}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerHold {
    Clear,
    Flagged,
    Disclosed,
}

/// Reachable hold combinations for a 2-partner room.
/// Invariant: at least one partner is `PartnerHold::Flagged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldState {
    a: PartnerHold,
    b: PartnerHold,
}

impl HoldState {
    pub const FLAGGED_A: Self = Self {
        a: PartnerHold::Flagged,
        b: PartnerHold::Clear,
    };
    pub const FLAGGED_B: Self = Self {
        a: PartnerHold::Clear,
        b: PartnerHold::Flagged,
    };
    pub const FLAGGED_BOTH: Self = Self {
        a: PartnerHold::Flagged,
        b: PartnerHold::Flagged,
    };
    pub const DISCLOSED_A: Self = Self {
        a: PartnerHold::Disclosed,
        b: PartnerHold::Flagged,
    };
    pub const DISCLOSED_B: Self = Self {
        a: PartnerHold::Flagged,
        b: PartnerHold::Disclosed,
    };

    pub const ALL: [Self; 5] = [
        Self::FLAGGED_A,
        Self::FLAGGED_B,
        Self::FLAGGED_BOTH,
        Self::DISCLOSED_A,
        Self::DISCLOSED_B,
    ];

    pub fn new(a: PartnerHold, b: PartnerHold) -> Option<Self> {
        if a == PartnerHold::Flagged || b == PartnerHold::Flagged {
            Some(Self { a, b })
        } else {
            None
        }
    }

    pub fn for_partner(self, partner: Partner) -> PartnerHold {
        match partner {
            Partner::A => self.a,
            Partner::B => self.b,
        }
    }

    pub fn is_flagged(self, partner: Partner) -> bool {
        !matches!(self.for_partner(partner), PartnerHold::Clear)
    }

    pub fn disclosures(self) -> Disclosures {
        Disclosures {
            a: self.a == PartnerHold::Disclosed,
            b: self.b == PartnerHold::Disclosed,
        }
    }

    pub fn as_str(self) -> &'static str {
        match (self.a, self.b) {
            (PartnerHold::Flagged, PartnerHold::Clear) => "FLAGGED_A",
            (PartnerHold::Clear, PartnerHold::Flagged) => "FLAGGED_B",
            (PartnerHold::Flagged, PartnerHold::Flagged) => "FLAGGED_BOTH",
            (PartnerHold::Disclosed, PartnerHold::Flagged) => "DISCLOSED_A",
            (PartnerHold::Flagged, PartnerHold::Disclosed) => "DISCLOSED_B",
            _ => unreachable!("HoldState constructor enforces at least one Flagged"),
        }
    }
}

impl fmt::Display for HoldState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HoldState {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|v| v.as_str() == s)
            .ok_or_else(|| {
                let names: Vec<_> = Self::ALL.iter().map(|v| v.as_str()).collect();
                format!("{s:?} is not one of [{}]", names.join(", "))
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomPhase {
    PendingPayment,
    Created,
    WaitingForPartner { sealed_by: Partner },
    Held(HoldState),
    Opened,
    Expired,
}

impl RoomPhase {
    pub fn status(&self) -> RoomStatus {
        match self {
            RoomPhase::PendingPayment => RoomStatus::PendingPayment,
            RoomPhase::Created => RoomStatus::Created,
            RoomPhase::WaitingForPartner { .. } => RoomStatus::WaitingForPartner,
            RoomPhase::Held(_) => RoomStatus::Held,
            RoomPhase::Opened => RoomStatus::Opened,
            RoomPhase::Expired => RoomStatus::Expired,
        }
    }

    pub fn sealed_by(&self) -> BTreeSet<Partner> {
        match self {
            RoomPhase::PendingPayment
            | RoomPhase::Created
            | RoomPhase::Opened
            | RoomPhase::Expired => BTreeSet::new(),
            RoomPhase::WaitingForPartner { sealed_by } => BTreeSet::from([*sealed_by]),
            RoomPhase::Held(_) => BTreeSet::from([Partner::A, Partner::B]),
        }
    }

    pub fn hold_state(&self) -> Option<HoldState> {
        match self {
            RoomPhase::Held(hold) => Some(*hold),
            _ => None,
        }
    }

    pub fn from_db(
        base: BaseLevel,
        status: RoomStatus,
        sealed_by: BTreeSet<Partner>,
        hold_state: Option<HoldState>,
    ) -> Result<Self, String> {
        match (status, hold_state) {
            (RoomStatus::PendingPayment, None)
                if base == BaseLevel::Verified && sealed_by.is_empty() =>
            {
                Ok(RoomPhase::PendingPayment)
            }
            (RoomStatus::Created, None) if sealed_by.is_empty() => Ok(RoomPhase::Created),
            (RoomStatus::WaitingForPartner, None) if sealed_by.len() == 1 => {
                let partner = *sealed_by.iter().next().expect("len == 1");
                if base == BaseLevel::Verified && partner != Partner::A {
                    return Err("verified room waiting with partner b sealed".into());
                }
                Ok(RoomPhase::WaitingForPartner { sealed_by: partner })
            }
            (RoomStatus::Held, Some(hold))
                if base == BaseLevel::Verified && sealed_by.len() == 2 =>
            {
                Ok(RoomPhase::Held(hold))
            }
            (RoomStatus::Opened, None) if sealed_by.is_empty() => Ok(RoomPhase::Opened),
            (RoomStatus::Expired, None) if sealed_by.is_empty() => Ok(RoomPhase::Expired),
            _ => Err(format!(
                "inconsistent room state: base={base} status={status} sealed={} hold={hold_state:?}",
                sealed_by.len()
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub level: VerificationLevel,
    pub phase: RoomPhase,
}

impl Room {
    pub fn status(&self) -> RoomStatus {
        self.phase.status()
    }

    pub fn sealed_by(&self) -> BTreeSet<Partner> {
        self.phase.sealed_by()
    }

    pub fn hold_state(&self) -> Option<HoldState> {
        self.phase.hold_state()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomEvent {
    PaymentConfirmed,
    FirstSubmitted {
        by: Partner,
        level: VerificationLevel,
    },
    SecondSubmitted {
        by: Partner,
        level: VerificationLevel,
    },
    Disclosed {
        by: Partner,
    },
    Reverified {
        by: Partner,
        level: VerificationLevel,
    },
    ReportRefreshed,
    TtlExpired,
}

impl RoomEvent {
    pub fn kind(&self) -> EventKind {
        match self {
            RoomEvent::PaymentConfirmed => EventKind::PaymentConfirmed,
            RoomEvent::FirstSubmitted { .. } => EventKind::FirstSubmitted,
            RoomEvent::SecondSubmitted { .. } => EventKind::SecondSubmitted,
            RoomEvent::Disclosed { .. } => EventKind::Disclosed,
            RoomEvent::Reverified { .. } => EventKind::Reverified,
            RoomEvent::ReportRefreshed => EventKind::ReportRefreshed,
            RoomEvent::TtlExpired => EventKind::TtlExpired,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    RoomCreated,
    PaymentConfirmed,
    FirstSubmitted,
    SecondSubmitted,
    HoldRequired,
    Disclosed,
    Reverified,
    ReportRefreshed,
    TtlExpired,
    Refunded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedEvent {
    pub event: EventKind,
    pub from: RoomStatus,
    pub to: RoomStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    SetPaidAt,
    SealInput,
    StoreOpenResults,
    StoreHoldNotices,
    DeleteSealedInputs,
    ClearNotices,
    MarkRefundDue,
    RecordEvent(RecordedEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CombineDecision {
    Open,
    Held { flagged: BTreeSet<Partner> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CombineOrigin {
    SecondSubmit,
    Disclose,
    Reverify,
}

/// Linear proof token constructible only by `transition`. Carries the exact `Disclosures` for the
/// enclave and resolves a `CombineDecision` into the next legal `RoomPhase` and ordered `Effect`s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCombine {
    from: RoomStatus,
    base: BaseLevel,
    origin: CombineOrigin,
    disclosures: Disclosures,
}

impl PendingCombine {
    pub fn from_status(&self) -> RoomStatus {
        self.from
    }

    pub fn disclosures(&self) -> Disclosures {
        self.disclosures
    }

    pub fn seals_input_before_combine(&self) -> bool {
        match self.origin {
            CombineOrigin::SecondSubmit => self.base == BaseLevel::Verified,
            CombineOrigin::Reverify => true,
            CombineOrigin::Disclose => false,
        }
    }

    pub fn resolve(
        self,
        decision: CombineDecision,
    ) -> Result<(RoomPhase, Vec<Effect>), TransitionError> {
        let origin_event = match self.origin {
            CombineOrigin::SecondSubmit => EventKind::SecondSubmitted,
            CombineOrigin::Disclose => EventKind::Disclosed,
            CombineOrigin::Reverify => EventKind::Reverified,
        };
        match decision {
            CombineDecision::Open => Ok((
                RoomPhase::Opened,
                vec![
                    Effect::StoreOpenResults,
                    Effect::DeleteSealedInputs,
                    Effect::RecordEvent(RecordedEvent {
                        event: origin_event,
                        from: self.from,
                        to: RoomStatus::Opened,
                    }),
                ],
            )),
            CombineDecision::Held { flagged } => {
                if self.base != BaseLevel::Verified {
                    return Err(TransitionError::InvalidCombineOutcome);
                }
                let partner_hold = |p: Partner, disclosed: bool| -> PartnerHold {
                    if !flagged.contains(&p) {
                        PartnerHold::Clear
                    } else if disclosed {
                        PartnerHold::Disclosed
                    } else {
                        PartnerHold::Flagged
                    }
                };
                let hold = HoldState::new(
                    partner_hold(Partner::A, self.disclosures.a),
                    partner_hold(Partner::B, self.disclosures.b),
                )
                .ok_or(TransitionError::InvalidCombineOutcome)?;

                let mut effects = vec![Effect::StoreHoldNotices];
                match self.origin {
                    CombineOrigin::SecondSubmit => {
                        effects.push(Effect::RecordEvent(RecordedEvent {
                            event: EventKind::SecondSubmitted,
                            from: RoomStatus::WaitingForPartner,
                            to: RoomStatus::WaitingForPartner,
                        }));
                        effects.push(Effect::RecordEvent(RecordedEvent {
                            event: EventKind::HoldRequired,
                            from: RoomStatus::WaitingForPartner,
                            to: RoomStatus::Held,
                        }));
                    }
                    CombineOrigin::Disclose | CombineOrigin::Reverify => {
                        effects.push(Effect::RecordEvent(RecordedEvent {
                            event: origin_event,
                            from: RoomStatus::Held,
                            to: RoomStatus::Held,
                        }));
                    }
                }
                Ok((RoomPhase::Held(hold), effects))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    Direct {
        next: RoomPhase,
        effects: Vec<Effect>,
    },
    NeedsCombine(PendingCombine),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransitionError {
    #[error("{event} is not allowed in {from}")]
    NotAllowed { from: RoomStatus, event: EventKind },
    #[error("this room asks for level {room}, and the submit completed {submitted}")]
    LevelMismatch {
        room: VerificationLevel,
        submitted: VerificationLevel,
    },
    #[error("combine returned an outcome that does not match the room state")]
    InvalidCombineOutcome,
}

/// Classifies an initial submit (`Created` or `WaitingForPartner`) as first or second.
/// Re-verification uses `RoomEvent::Reverified` explicitly.
pub fn submit_event(room: &Room, by: Partner, level: VerificationLevel) -> RoomEvent {
    match room.phase {
        RoomPhase::WaitingForPartner { sealed_by } if sealed_by != by => {
            RoomEvent::SecondSubmitted { by, level }
        }
        _ => RoomEvent::FirstSubmitted { by, level },
    }
}

pub fn transition(room: &Room, event: &RoomEvent) -> Result<Transition, TransitionError> {
    if let RoomEvent::FirstSubmitted { level, .. }
    | RoomEvent::SecondSubmitted { level, .. }
    | RoomEvent::Reverified { level, .. } = event
        && *level != room.level
    {
        return Err(TransitionError::LevelMismatch {
            room: room.level.clone(),
            submitted: level.clone(),
        });
    }
    let from = room.status();
    let not_allowed = || TransitionError::NotAllowed {
        from,
        event: event.kind(),
    };
    match (&room.phase, event) {
        (RoomPhase::PendingPayment, RoomEvent::PaymentConfirmed)
            if room.level.base == BaseLevel::Verified =>
        {
            Ok(Transition::Direct {
                next: RoomPhase::Created,
                effects: vec![
                    Effect::SetPaidAt,
                    Effect::RecordEvent(RecordedEvent {
                        event: EventKind::PaymentConfirmed,
                        from: RoomStatus::PendingPayment,
                        to: RoomStatus::Created,
                    }),
                ],
            })
        }
        (RoomPhase::PendingPayment, RoomEvent::TtlExpired)
            if room.level.base == BaseLevel::Verified =>
        {
            Ok(Transition::Direct {
                next: RoomPhase::Expired,
                effects: vec![Effect::RecordEvent(RecordedEvent {
                    event: EventKind::TtlExpired,
                    from: RoomStatus::PendingPayment,
                    to: RoomStatus::Expired,
                })],
            })
        }
        (RoomPhase::Created, RoomEvent::FirstSubmitted { by, .. })
            if room.level.base == BaseLevel::SelfTyped || *by == Partner::A =>
        {
            Ok(Transition::Direct {
                next: RoomPhase::WaitingForPartner { sealed_by: *by },
                effects: vec![
                    Effect::SealInput,
                    Effect::RecordEvent(RecordedEvent {
                        event: EventKind::FirstSubmitted,
                        from: RoomStatus::Created,
                        to: RoomStatus::WaitingForPartner,
                    }),
                ],
            })
        }
        (RoomPhase::WaitingForPartner { sealed_by }, RoomEvent::FirstSubmitted { by, .. })
            if *sealed_by == *by && room.level.base == BaseLevel::SelfTyped =>
        {
            Ok(Transition::Direct {
                next: RoomPhase::WaitingForPartner { sealed_by: *by },
                effects: vec![Effect::SealInput],
            })
        }
        (RoomPhase::WaitingForPartner { sealed_by }, RoomEvent::SecondSubmitted { by, .. })
            if *sealed_by != *by
                && (room.level.base == BaseLevel::SelfTyped || *by == Partner::B) =>
        {
            Ok(Transition::NeedsCombine(PendingCombine {
                from: RoomStatus::WaitingForPartner,
                base: room.level.base,
                origin: CombineOrigin::SecondSubmit,
                disclosures: Disclosures::NONE,
            }))
        }
        (RoomPhase::Held(hold), RoomEvent::Disclosed { by })
            if room.level.base == BaseLevel::Verified =>
        {
            match hold.for_partner(*by) {
                PartnerHold::Clear => Err(not_allowed()),
                PartnerHold::Disclosed => Ok(Transition::Direct {
                    next: RoomPhase::Held(*hold),
                    effects: vec![],
                }),
                PartnerHold::Flagged => {
                    let mut disclosures = hold.disclosures();
                    match by {
                        Partner::A => disclosures.a = true,
                        Partner::B => disclosures.b = true,
                    }
                    Ok(Transition::NeedsCombine(PendingCombine {
                        from: RoomStatus::Held,
                        base: BaseLevel::Verified,
                        origin: CombineOrigin::Disclose,
                        disclosures,
                    }))
                }
            }
        }
        (RoomPhase::Held(hold), RoomEvent::Reverified { by, .. })
            if room.level.base == BaseLevel::Verified && hold.is_flagged(*by) =>
        {
            let mut disclosures = hold.disclosures();
            match by {
                Partner::A => disclosures.a = false,
                Partner::B => disclosures.b = false,
            }
            Ok(Transition::NeedsCombine(PendingCombine {
                from: RoomStatus::Held,
                base: BaseLevel::Verified,
                origin: CombineOrigin::Reverify,
                disclosures,
            }))
        }
        (RoomPhase::Opened, RoomEvent::ReportRefreshed)
            if room.level.base == BaseLevel::Verified =>
        {
            Ok(Transition::Direct {
                next: RoomPhase::Opened,
                effects: vec![Effect::RecordEvent(RecordedEvent {
                    event: EventKind::ReportRefreshed,
                    from: RoomStatus::Opened,
                    to: RoomStatus::Opened,
                })],
            })
        }
        (
            RoomPhase::Created | RoomPhase::WaitingForPartner { .. } | RoomPhase::Held(_),
            RoomEvent::TtlExpired,
        ) => {
            let mut effects = vec![Effect::DeleteSealedInputs, Effect::ClearNotices];
            if room.level.base == BaseLevel::Verified {
                effects.push(Effect::MarkRefundDue);
            }
            effects.push(Effect::RecordEvent(RecordedEvent {
                event: EventKind::TtlExpired,
                from,
                to: RoomStatus::Expired,
            }));
            Ok(Transition::Direct {
                next: RoomPhase::Expired,
                effects,
            })
        }
        _ => Err(not_allowed()),
    }
}

pub fn is_expirable(status: RoomStatus) -> bool {
    matches!(
        status,
        RoomStatus::PendingPayment
            | RoomStatus::Created
            | RoomStatus::WaitingForPartner
            | RoomStatus::Held
    )
}

pub fn is_overdue(created_at: OffsetDateTime, now: OffsetDateTime) -> bool {
    now >= created_at + ROOM_TTL
}

macro_rules! named {
    ($ty:ident { $($(#[$meta:meta])* $variant:ident => $name:literal),* $(,)? }) => {
        impl $ty {
            pub const ALL: &[$ty] = &[$($(#[$meta])* $ty::$variant),*];

            pub fn as_str(self) -> &'static str {
                match self {
                    $($(#[$meta])* $ty::$variant => $name),*
                }
            }
        }

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl FromStr for $ty {
            type Err = String;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::ALL.iter().copied().find(|v| v.as_str() == s).ok_or_else(|| {
                    let names: Vec<_> = Self::ALL.iter().map(|v| v.as_str()).collect();
                    format!("{s:?} is not one of [{}]", names.join(", "))
                })
            }
        }
    };
}

named!(RoomStatus {
    PendingPayment => "PENDING_PAYMENT",
    Created => "CREATED",
    WaitingForPartner => "WAITING_FOR_PARTNER",
    Held => "HELD",
    Opened => "OPENED",
    Expired => "EXPIRED",
});

named!(Partner {
    A => "a",
    B => "b",
});

named!(BaseLevel {
    SelfTyped => "SELF_TYPED",
    Verified => "VERIFIED",
});

named!(Module {
    #[cfg(test)]
    TestOnly => "TEST_ONLY",
});

named!(EventKind {
    RoomCreated => "ROOM_CREATED",
    PaymentConfirmed => "PAYMENT_CONFIRMED",
    FirstSubmitted => "FIRST_SUBMITTED",
    SecondSubmitted => "SECOND_SUBMITTED",
    HoldRequired => "HOLD_REQUIRED",
    Disclosed => "DISCLOSED",
    Reverified => "REVERIFIED",
    ReportRefreshed => "REPORT_REFRESHED",
    TtlExpired => "TTL_EXPIRED",
    Refunded => "REFUNDED",
});

#[cfg(test)]
mod tests {
    use super::*;
    use RoomStatus as S;

    fn self_room(phase: RoomPhase) -> Room {
        Room {
            level: VerificationLevel::self_typed(),
            phase,
        }
    }

    fn verified_room(phase: RoomPhase) -> Room {
        Room {
            level: VerificationLevel::verified_all_checks(),
            phase,
        }
    }

    fn events_for(level: &VerificationLevel) -> Vec<RoomEvent> {
        let mut out = vec![
            RoomEvent::PaymentConfirmed,
            RoomEvent::TtlExpired,
            RoomEvent::ReportRefreshed,
        ];
        for by in Partner::ALL {
            out.push(RoomEvent::FirstSubmitted {
                by: *by,
                level: level.clone(),
            });
            out.push(RoomEvent::SecondSubmitted {
                by: *by,
                level: level.clone(),
            });
            out.push(RoomEvent::Disclosed { by: *by });
            out.push(RoomEvent::Reverified {
                by: *by,
                level: level.clone(),
            });
        }
        out
    }

    #[test]
    fn self_typed_exhaustive_transition_matrix() {
        let level = VerificationLevel::self_typed();
        let phases = vec![
            RoomPhase::Created,
            RoomPhase::WaitingForPartner {
                sealed_by: Partner::A,
            },
            RoomPhase::WaitingForPartner {
                sealed_by: Partner::B,
            },
            RoomPhase::Opened,
            RoomPhase::Expired,
        ];
        let events = events_for(&level);
        let mut allowed = 0;

        for phase in &phases {
            for event in &events {
                let r = self_room(phase.clone());
                let expected_ok = match (phase, event) {
                    (RoomPhase::Created, RoomEvent::FirstSubmitted { .. }) => true,
                    (
                        RoomPhase::WaitingForPartner { sealed_by },
                        RoomEvent::FirstSubmitted { by, .. },
                    ) => sealed_by == by,
                    (
                        RoomPhase::WaitingForPartner { sealed_by },
                        RoomEvent::SecondSubmitted { by, .. },
                    ) => sealed_by != by,
                    (
                        RoomPhase::Created | RoomPhase::WaitingForPartner { .. },
                        RoomEvent::TtlExpired,
                    ) => true,
                    _ => false,
                };
                let got = transition(&r, event);
                if expected_ok {
                    allowed += 1;
                    assert!(got.is_ok(), "{r:?} {event:?} should be allowed: {got:?}");
                    if let Ok(Transition::NeedsCombine(pending)) = got {
                        assert!(!pending.seals_input_before_combine());
                        assert_eq!(pending.disclosures(), Disclosures::NONE);
                        let (next, effects) = pending
                            .clone()
                            .resolve(CombineDecision::Open)
                            .expect("self-typed open resolves");
                        assert_eq!(next, RoomPhase::Opened);
                        assert_eq!(
                            effects,
                            vec![
                                Effect::StoreOpenResults,
                                Effect::DeleteSealedInputs,
                                Effect::RecordEvent(RecordedEvent {
                                    event: EventKind::SecondSubmitted,
                                    from: S::WaitingForPartner,
                                    to: S::Opened,
                                }),
                            ]
                        );
                        assert_eq!(
                            pending.resolve(CombineDecision::Held {
                                flagged: BTreeSet::from([Partner::B]),
                            }),
                            Err(TransitionError::InvalidCombineOutcome)
                        );
                    }
                } else {
                    assert_eq!(
                        got,
                        Err(TransitionError::NotAllowed {
                            from: r.status(),
                            event: event.kind(),
                        }),
                        "{r:?} {event:?}"
                    );
                }
            }
        }
        assert_eq!(allowed, 2 + 2 + 2 + 3);
    }

    #[test]
    fn verified_exhaustive_transition_matrix() {
        let level = VerificationLevel::verified_all_checks();
        let mut phases = vec![
            RoomPhase::PendingPayment,
            RoomPhase::Created,
            RoomPhase::WaitingForPartner {
                sealed_by: Partner::A,
            },
            RoomPhase::Opened,
            RoomPhase::Expired,
        ];
        for hold in HoldState::ALL {
            phases.push(RoomPhase::Held(hold));
        }
        let events = events_for(&level);
        let mut allowed = 0;

        for phase in &phases {
            for event in &events {
                let r = verified_room(phase.clone());
                let expected_ok = match (phase, event) {
                    (RoomPhase::PendingPayment, RoomEvent::PaymentConfirmed) => true,
                    (RoomPhase::Created, RoomEvent::FirstSubmitted { by: Partner::A, .. }) => true,
                    (
                        RoomPhase::WaitingForPartner {
                            sealed_by: Partner::A,
                        },
                        RoomEvent::SecondSubmitted { by: Partner::B, .. },
                    ) => true,
                    (RoomPhase::Held(hold), RoomEvent::Disclosed { by }) => hold.is_flagged(*by),
                    (RoomPhase::Held(hold), RoomEvent::Reverified { by, .. }) => {
                        hold.is_flagged(*by)
                    }
                    (RoomPhase::Opened, RoomEvent::ReportRefreshed) => true,
                    (
                        RoomPhase::PendingPayment
                        | RoomPhase::Created
                        | RoomPhase::WaitingForPartner { .. }
                        | RoomPhase::Held(_),
                        RoomEvent::TtlExpired,
                    ) => true,
                    _ => false,
                };
                let got = transition(&r, event);
                if expected_ok {
                    allowed += 1;
                    assert!(got.is_ok(), "{r:?} {event:?} should be allowed: {got:?}");
                    if matches!(event, RoomEvent::TtlExpired)
                        && let Ok(Transition::Direct { effects, .. }) = &got
                    {
                        let marks_refund = effects.contains(&Effect::MarkRefundDue);
                        assert_eq!(
                            marks_refund,
                            !matches!(phase, RoomPhase::PendingPayment),
                            "{phase:?}"
                        );
                    }
                } else {
                    assert_eq!(
                        got,
                        Err(TransitionError::NotAllowed {
                            from: r.status(),
                            event: event.kind(),
                        }),
                        "{r:?} {event:?}"
                    );
                }
            }
        }
        assert_eq!(allowed, 2 + 2 + 2 + 21 + 1);
    }

    #[test]
    fn verified_rejects_partner_b_first() {
        let r = verified_room(RoomPhase::Created);
        let err = transition(
            &r,
            &RoomEvent::FirstSubmitted {
                by: Partner::B,
                level: r.level.clone(),
            },
        )
        .unwrap_err();
        assert_eq!(
            err,
            TransitionError::NotAllowed {
                from: S::Created,
                event: EventKind::FirstSubmitted,
            }
        );
    }

    #[test]
    fn hold_disclose_and_reverify_disclosures_are_exact() {
        let level = VerificationLevel::verified_all_checks();

        let held_both = verified_room(RoomPhase::Held(HoldState::FLAGGED_BOTH));
        let Transition::NeedsCombine(pending_a) =
            transition(&held_both, &RoomEvent::Disclosed { by: Partner::A }).unwrap()
        else {
            panic!("expected NeedsCombine");
        };
        assert_eq!(pending_a.disclosures(), Disclosures { a: true, b: false });
        assert!(!pending_a.seals_input_before_combine());
        let (next, effects) = pending_a
            .resolve(CombineDecision::Held {
                flagged: BTreeSet::from([Partner::A, Partner::B]),
            })
            .unwrap();
        assert_eq!(next, RoomPhase::Held(HoldState::DISCLOSED_A));
        assert_eq!(
            effects,
            vec![
                Effect::StoreHoldNotices,
                Effect::RecordEvent(RecordedEvent {
                    event: EventKind::Disclosed,
                    from: S::Held,
                    to: S::Held,
                }),
            ]
        );

        let disclosed_a = verified_room(next);
        assert_eq!(
            transition(&disclosed_a, &RoomEvent::Disclosed { by: Partner::A }).unwrap(),
            Transition::Direct {
                next: RoomPhase::Held(HoldState::DISCLOSED_A),
                effects: vec![],
            }
        );

        let Transition::NeedsCombine(reverify_a) = transition(
            &disclosed_a,
            &RoomEvent::Reverified {
                by: Partner::A,
                level: level.clone(),
            },
        )
        .unwrap() else {
            panic!("expected NeedsCombine");
        };
        assert!(reverify_a.seals_input_before_combine());
        assert_eq!(reverify_a.disclosures(), Disclosures { a: false, b: false });
        let (after_clear_a, _) = reverify_a
            .resolve(CombineDecision::Held {
                flagged: BTreeSet::from([Partner::B]),
            })
            .unwrap();
        assert_eq!(after_clear_a, RoomPhase::Held(HoldState::FLAGGED_B));

        let Transition::NeedsCombine(reverify_b) = transition(
            &disclosed_a,
            &RoomEvent::Reverified {
                by: Partner::B,
                level,
            },
        )
        .unwrap() else {
            panic!("expected NeedsCombine");
        };
        assert_eq!(reverify_b.disclosures(), Disclosures { a: true, b: false });
        let (opened, effects) = reverify_b.resolve(CombineDecision::Open).unwrap();
        assert_eq!(opened, RoomPhase::Opened);
        assert_eq!(
            effects,
            vec![
                Effect::StoreOpenResults,
                Effect::DeleteSealedInputs,
                Effect::RecordEvent(RecordedEvent {
                    event: EventKind::Reverified,
                    from: S::Held,
                    to: S::Opened,
                }),
            ]
        );
    }

    #[test]
    fn second_submit_held_records_second_submitted_then_hold_required() {
        let waiting = verified_room(RoomPhase::WaitingForPartner {
            sealed_by: Partner::A,
        });
        let Transition::NeedsCombine(pending) = transition(
            &waiting,
            &RoomEvent::SecondSubmitted {
                by: Partner::B,
                level: waiting.level.clone(),
            },
        )
        .unwrap() else {
            panic!("expected NeedsCombine");
        };
        assert!(pending.seals_input_before_combine());
        let (next, effects) = pending
            .resolve(CombineDecision::Held {
                flagged: BTreeSet::from([Partner::B]),
            })
            .unwrap();
        assert_eq!(next, RoomPhase::Held(HoldState::FLAGGED_B));
        assert_eq!(
            effects,
            vec![
                Effect::StoreHoldNotices,
                Effect::RecordEvent(RecordedEvent {
                    event: EventKind::SecondSubmitted,
                    from: S::WaitingForPartner,
                    to: S::WaitingForPartner,
                }),
                Effect::RecordEvent(RecordedEvent {
                    event: EventKind::HoldRequired,
                    from: S::WaitingForPartner,
                    to: S::Held,
                }),
            ]
        );
    }

    #[test]
    fn level_and_check_differences_return_level_mismatch() {
        let all = VerificationLevel::verified_all_checks();
        let subset = VerificationLevel::verified([CheckKind::NationalTax, CheckKind::LocalTax]);
        let self_typed = VerificationLevel::self_typed();
        let with_module = VerificationLevel {
            base: BaseLevel::SelfTyped,
            checks: BTreeSet::new(),
            modules: BTreeSet::from([Module::TestOnly]),
        };

        for (room_level, submitted) in [
            (all.clone(), subset.clone()),
            (subset.clone(), all.clone()),
            (all.clone(), self_typed.clone()),
            (self_typed.clone(), all.clone()),
            (self_typed.clone(), with_module.clone()),
            (with_module, self_typed),
        ] {
            let created = Room {
                level: room_level.clone(),
                phase: RoomPhase::Created,
            };
            let err = transition(
                &created,
                &RoomEvent::FirstSubmitted {
                    by: Partner::A,
                    level: submitted.clone(),
                },
            )
            .unwrap_err();
            assert_eq!(
                err,
                TransitionError::LevelMismatch {
                    room: room_level.clone(),
                    submitted: submitted.clone(),
                }
            );

            if room_level.base == BaseLevel::Verified {
                let held = Room {
                    level: room_level.clone(),
                    phase: RoomPhase::Held(HoldState::FLAGGED_B),
                };
                let err = transition(
                    &held,
                    &RoomEvent::Reverified {
                        by: Partner::B,
                        level: submitted.clone(),
                    },
                )
                .unwrap_err();
                assert_eq!(
                    err,
                    TransitionError::LevelMismatch {
                        room: room_level,
                        submitted,
                    }
                );
            }
        }
    }

    #[test]
    fn self_typed_level_rejects_checks() {
        assert!(
            VerificationLevel::from_parts("SELF_TYPED", &["national_tax".into()], &[]).is_err()
        );
        assert_eq!(
            VerificationLevel::from_parts(
                "VERIFIED",
                &["local_tax".into(), "national_tax".into()],
                &[]
            )
            .unwrap()
            .check_names(),
            vec!["national_tax", "local_tax"]
        );
    }

    #[test]
    fn hold_state_round_trips_and_rejects_illegal_combinations() {
        for h in HoldState::ALL {
            assert_eq!(h.as_str().parse::<HoldState>(), Ok(h));
        }
        assert!(HoldState::new(PartnerHold::Clear, PartnerHold::Clear).is_none());
        assert!(HoldState::new(PartnerHold::Disclosed, PartnerHold::Clear).is_none());
        assert!(HoldState::new(PartnerHold::Disclosed, PartnerHold::Disclosed).is_none());
    }

    #[test]
    fn overdue_after_seven_days() {
        let t = OffsetDateTime::UNIX_EPOCH;
        assert!(!is_overdue(t, t + Duration::days(7) - Duration::seconds(1)));
        assert!(is_overdue(t, t + Duration::days(7)));
    }

    #[test]
    fn names_round_trip() {
        for s in S::ALL {
            assert_eq!(s.as_str().parse::<RoomStatus>(), Ok(*s));
        }
        for e in EventKind::ALL {
            assert_eq!(e.as_str().parse::<EventKind>(), Ok(*e));
        }
        for b in BaseLevel::ALL {
            assert_eq!(b.as_str().parse::<BaseLevel>(), Ok(*b));
        }
        assert!("HEALTH_CHECKUP".parse::<Module>().is_err());
    }
}
