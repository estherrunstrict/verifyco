//! The room state machine. Pure: no clock, no database, no input values.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use time::{Duration, OffsetDateTime};

/// A room still waiting for its partners this long after creation expires.
pub const ROOM_TTL: Duration = Duration::days(7);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomStatus {
    Created,
    WaitingForPartner,
    Opened,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Partner {
    A,
    B,
}

/// The base of a verification level. Phase 0 has only self-typed numbers; `VERIFIED` adds a
/// variant here, not a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseLevel {
    SelfTyped,
}

/// A verification module on top of the base level. Phase 0 has none. `HEALTH_CHECKUP` and
/// `MARRIAGE_HISTORY` become variants once the brief's gates clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Module {
    /// Lets the tests build a second level while phase 0 has only one.
    #[cfg(test)]
    TestOnly,
}

/// The level a room asks of both partners (brief decision 6). It is fixed when the room is
/// created, and every submit must carry exactly this level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationLevel {
    pub base: BaseLevel,
    pub modules: BTreeSet<Module>,
}

impl VerificationLevel {
    pub fn self_typed() -> Self {
        Self {
            base: BaseLevel::SelfTyped,
            modules: BTreeSet::new(),
        }
    }

    /// The module names in sorted order, as stored in `rooms.modules`.
    pub fn module_names(&self) -> Vec<&'static str> {
        self.modules.iter().map(|m| m.as_str()).collect()
    }

    pub fn from_names(base: &str, modules: &[String]) -> Result<Self, String> {
        Ok(Self {
            base: base.parse()?,
            modules: modules
                .iter()
                .map(|m| m.parse())
                .collect::<Result<_, _>>()?,
        })
    }
}

impl fmt::Display for VerificationLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.base.as_str())?;
        for module in &self.modules {
            write!(f, "+{module}")?;
        }
        Ok(())
    }
}

/// What the state machine needs to know about a room. It holds no input and no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Room {
    pub status: RoomStatus,
    pub level: VerificationLevel,
    /// The partner whose sealed input is waiting, if any.
    pub sealed_by: Option<Partner>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoomEvent {
    FirstSubmitted {
        by: Partner,
        level: VerificationLevel,
    },
    SecondSubmitted {
        by: Partner,
        level: VerificationLevel,
    },
    TtlExpired,
}

impl RoomEvent {
    pub fn kind(&self) -> EventKind {
        match self {
            RoomEvent::FirstSubmitted { .. } => EventKind::FirstSubmitted,
            RoomEvent::SecondSubmitted { .. } => EventKind::SecondSubmitted,
            RoomEvent::TtlExpired => EventKind::TtlExpired,
        }
    }
}

/// The name a transition is recorded under in `room_events`. `RoomCreated` marks a room's
/// first row and is not an event `transition` accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    RoomCreated,
    FirstSubmitted,
    SecondSubmitted,
    TtlExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Encrypt the submitter's input with the room key and store it, replacing an earlier one.
    SealInput,
    /// Open the waiting input with the room key, compute both private results and the shared
    /// report from the two inputs, and store only those results.
    OpenAndCompute,
    /// Delete the room's sealed input.
    DeleteSealedInput,
    /// Append the transition to `room_events`.
    RecordEvent,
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
}

/// Which event a submit by `by` is. The partner whose input is already sealed submits again as
/// a first submit, which replaces their input.
pub fn submit_event(room: &Room, by: Partner, level: VerificationLevel) -> RoomEvent {
    match room.sealed_by {
        Some(sealed) if sealed != by => RoomEvent::SecondSubmitted { by, level },
        _ => RoomEvent::FirstSubmitted { by, level },
    }
}

pub fn transition(
    room: &Room,
    event: &RoomEvent,
) -> Result<(RoomStatus, Vec<Effect>), TransitionError> {
    use Effect::*;
    use RoomStatus as S;
    if let RoomEvent::FirstSubmitted { level, .. } | RoomEvent::SecondSubmitted { level, .. } =
        event
        && *level != room.level
    {
        return Err(TransitionError::LevelMismatch {
            room: room.level.clone(),
            submitted: level.clone(),
        });
    }
    let not_allowed = || TransitionError::NotAllowed {
        from: room.status,
        event: event.kind(),
    };
    match (room.status, event) {
        (S::Created, RoomEvent::FirstSubmitted { .. }) if room.sealed_by.is_none() => {
            Ok((S::WaitingForPartner, vec![SealInput, RecordEvent]))
        }
        (S::WaitingForPartner, RoomEvent::FirstSubmitted { by, .. })
            if room.sealed_by == Some(*by) =>
        {
            Ok((S::WaitingForPartner, vec![SealInput]))
        }
        (S::WaitingForPartner, RoomEvent::SecondSubmitted { by, .. })
            if room.sealed_by.is_some_and(|sealed| sealed != *by) =>
        {
            Ok((
                S::Opened,
                vec![OpenAndCompute, DeleteSealedInput, RecordEvent],
            ))
        }
        (S::Created | S::WaitingForPartner, RoomEvent::TtlExpired) => {
            Ok((S::Expired, vec![DeleteSealedInput, RecordEvent]))
        }
        _ => Err(not_allowed()),
    }
}

/// Whether a room created at `created_at` has outlived its time to open.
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
    Created => "CREATED",
    WaitingForPartner => "WAITING_FOR_PARTNER",
    Opened => "OPENED",
    Expired => "EXPIRED",
});

named!(Partner {
    A => "a",
    B => "b",
});

named!(BaseLevel {
    SelfTyped => "SELF_TYPED",
});

named!(Module {
    #[cfg(test)]
    TestOnly => "TEST_ONLY",
});

named!(EventKind {
    RoomCreated => "ROOM_CREATED",
    FirstSubmitted => "FIRST_SUBMITTED",
    SecondSubmitted => "SECOND_SUBMITTED",
    TtlExpired => "TTL_EXPIRED",
});

#[cfg(test)]
mod tests {
    use super::*;
    use Effect::*;
    use RoomStatus as S;

    fn room(status: RoomStatus, sealed_by: Option<Partner>) -> Room {
        Room {
            status,
            level: VerificationLevel::self_typed(),
            sealed_by,
        }
    }

    fn first(by: Partner) -> RoomEvent {
        RoomEvent::FirstSubmitted {
            by,
            level: VerificationLevel::self_typed(),
        }
    }

    fn second(by: Partner) -> RoomEvent {
        RoomEvent::SecondSubmitted {
            by,
            level: VerificationLevel::self_typed(),
        }
    }

    fn with_module() -> VerificationLevel {
        VerificationLevel {
            base: BaseLevel::SelfTyped,
            modules: BTreeSet::from([Module::TestOnly]),
        }
    }

    #[test]
    fn first_submit_seals_and_waits() {
        for by in Partner::ALL {
            assert_eq!(
                transition(&room(S::Created, None), &first(*by)),
                Ok((S::WaitingForPartner, vec![SealInput, RecordEvent]))
            );
        }
    }

    #[test]
    fn same_partner_resubmit_replaces_the_seal_without_an_event() {
        for by in Partner::ALL {
            assert_eq!(
                transition(&room(S::WaitingForPartner, Some(*by)), &first(*by)),
                Ok((S::WaitingForPartner, vec![SealInput]))
            );
        }
    }

    #[test]
    fn second_submit_by_the_other_partner_opens() {
        for (sealed, by) in [(Partner::A, Partner::B), (Partner::B, Partner::A)] {
            assert_eq!(
                transition(&room(S::WaitingForPartner, Some(sealed)), &second(by)),
                Ok((
                    S::Opened,
                    vec![OpenAndCompute, DeleteSealedInput, RecordEvent]
                ))
            );
        }
    }

    #[test]
    fn ttl_expires_an_unopened_room_and_deletes_its_seal() {
        assert_eq!(
            transition(&room(S::Created, None), &RoomEvent::TtlExpired),
            Ok((S::Expired, vec![DeleteSealedInput, RecordEvent]))
        );
        assert_eq!(
            transition(
                &room(S::WaitingForPartner, Some(Partner::A)),
                &RoomEvent::TtlExpired
            ),
            Ok((S::Expired, vec![DeleteSealedInput, RecordEvent]))
        );
    }

    /// Every (status, sealed_by, event) the allowed table above does not name is rejected.
    #[test]
    fn every_other_transition_is_rejected() {
        let sealed = [None, Some(Partner::A), Some(Partner::B)];
        let mut events = vec![RoomEvent::TtlExpired];
        for by in Partner::ALL {
            events.push(first(*by));
            events.push(second(*by));
        }
        let mut allowed = 0;
        for status in S::ALL {
            for sealed_by in sealed {
                for event in &events {
                    let r = room(*status, sealed_by);
                    let expected_ok = match (status, sealed_by, event) {
                        (S::Created, None, RoomEvent::FirstSubmitted { .. }) => true,
                        (S::WaitingForPartner, Some(s), RoomEvent::FirstSubmitted { by, .. }) => {
                            s == *by
                        }
                        (S::WaitingForPartner, Some(s), RoomEvent::SecondSubmitted { by, .. }) => {
                            s != *by
                        }
                        (S::Created | S::WaitingForPartner, _, RoomEvent::TtlExpired) => true,
                        _ => false,
                    };
                    let got = transition(&r, event);
                    if expected_ok {
                        allowed += 1;
                        assert!(got.is_ok(), "{r:?} {event:?} should be allowed: {got:?}");
                    } else {
                        assert_eq!(
                            got,
                            Err(TransitionError::NotAllowed {
                                from: *status,
                                event: event.kind()
                            }),
                            "{r:?} {event:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(allowed, 2 + 2 + 2 + 6);
    }

    #[test]
    fn opened_and_expired_rooms_take_nothing() {
        for status in [S::Opened, S::Expired] {
            for event in [first(Partner::A), second(Partner::B), RoomEvent::TtlExpired] {
                assert!(matches!(
                    transition(&room(status, None), &event),
                    Err(TransitionError::NotAllowed { .. })
                ));
            }
        }
    }

    /// A submit whose level differs from the room's is refused whichever partner submits first,
    /// and whether the submit has more or fewer modules than the room asks for.
    #[test]
    fn a_submit_at_another_level_is_level_mismatch_for_both_partner_orders() {
        let pairs = [
            (VerificationLevel::self_typed(), with_module()),
            (with_module(), VerificationLevel::self_typed()),
        ];
        for (room_level, submitted) in pairs {
            for (sealed, by) in [(Partner::A, Partner::B), (Partner::B, Partner::A)] {
                let waiting = Room {
                    status: S::WaitingForPartner,
                    level: room_level.clone(),
                    sealed_by: Some(sealed),
                };
                let mismatch = Err(TransitionError::LevelMismatch {
                    room: room_level.clone(),
                    submitted: submitted.clone(),
                });
                let event = submit_event(&waiting, by, submitted.clone());
                assert_eq!(event.kind(), EventKind::SecondSubmitted);
                assert_eq!(transition(&waiting, &event), mismatch);

                let created = Room {
                    status: S::Created,
                    level: room_level.clone(),
                    sealed_by: None,
                };
                let event = submit_event(&created, sealed, submitted.clone());
                assert_eq!(transition(&created, &event), mismatch);
            }
        }
    }

    #[test]
    fn level_shows_base_and_modules() {
        assert_eq!(VerificationLevel::self_typed().to_string(), "SELF_TYPED");
        assert_eq!(with_module().to_string(), "SELF_TYPED+TEST_ONLY");
        assert_eq!(
            VerificationLevel::from_names("SELF_TYPED", &["TEST_ONLY".into()]),
            Ok(with_module())
        );
    }

    #[test]
    fn submit_event_names_first_and_second() {
        let level = VerificationLevel::self_typed;
        assert_eq!(
            submit_event(&room(S::Created, None), Partner::B, level()),
            first(Partner::B)
        );
        assert_eq!(
            submit_event(
                &room(S::WaitingForPartner, Some(Partner::A)),
                Partner::A,
                level()
            ),
            first(Partner::A)
        );
        assert_eq!(
            submit_event(
                &room(S::WaitingForPartner, Some(Partner::A)),
                Partner::B,
                level()
            ),
            second(Partner::B)
        );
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
        assert!("SELF_TYPED".parse::<BaseLevel>().is_ok());
        assert!("HEALTH_CHECKUP".parse::<Module>().is_err());
    }
}
