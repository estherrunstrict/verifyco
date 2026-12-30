use std::fmt;

use engine::{
    CheckKind, PercentileTable, PrivateResult, ReportError, verified_marriage_plan,
    verified_private_result, verified_report,
};
use serde::{Deserialize, Serialize};

use crate::keys::KeyRing;
use crate::token::{
    DisclosureChoice, Partner, PartnerToken, ReportOutcome, ReportPayload, ReportToken,
    TOKEN_VERSION, TokenError, UnixSeconds, scrub_coarse_input,
};

pub const DEFAULT_REPORT_TTL_SECS: i64 = 24 * 60 * 60;

/// Optional disclosure flags passed by the app when re-combining a held room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disclosures {
    #[serde(default)]
    pub a: bool,
    #[serde(default)]
    pub b: bool,
}

impl Disclosures {
    pub const NONE: Self = Self { a: false, b: false };
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombineOutput {
    pub report_token: ReportToken,
    pub held: bool,
    pub flagged: Vec<Partner>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disclosed: Vec<Partner>,
    pub private_a: PrivateResult,
    pub private_b: PrivateResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombineError {
    Token(TokenError),
    RoomMismatch,
    SamePartner,
    LevelMismatch,
    NotFlagged,
    HeldNotRefreshable,
    MissingSegment,
    YearsSpan,
    InvalidTtl,
}

impl CombineError {
    pub fn code(self) -> &'static str {
        match self {
            CombineError::Token(err) => err.code(),
            CombineError::RoomMismatch => "room_mismatch",
            CombineError::SamePartner => "same_partner",
            CombineError::LevelMismatch => "level_mismatch",
            CombineError::NotFlagged => "not_flagged",
            CombineError::HeldNotRefreshable => "token_held",
            CombineError::MissingSegment => "missing_segment",
            CombineError::YearsSpan => "years_span",
            CombineError::InvalidTtl => "invalid_ttl",
        }
    }
}

impl fmt::Display for CombineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for CombineError {}

impl From<TokenError> for CombineError {
    fn from(err: TokenError) -> Self {
        CombineError::Token(err)
    }
}

/// Opens both partner tokens, verifies room/partner/level symmetry (decision 6), computes both
/// private results and the shared report, and signs either an `Open` or `Held` `ReportToken`.
pub fn combine(
    ring: &KeyRing,
    table: &PercentileTable,
    first: &PartnerToken,
    second: &PartnerToken,
    disclosures: Disclosures,
    report_ttl_secs: i64,
    now: UnixSeconds,
) -> Result<CombineOutput, CombineError> {
    if report_ttl_secs <= 0 {
        return Err(CombineError::InvalidTtl);
    }
    let expires_at = now
        .checked_add_secs(report_ttl_secs)
        .ok_or(CombineError::InvalidTtl)?;

    let t1 = first.open(ring, now)?;
    let t2 = second.open(ring, now)?;

    if t1.header.room_id != t2.header.room_id {
        return Err(CombineError::RoomMismatch);
    }
    if t1.header.partner == t2.header.partner {
        return Err(CombineError::SamePartner);
    }
    if t1.header.level != t2.header.level {
        return Err(CombineError::LevelMismatch);
    }

    let (a, b) = match t1.header.partner {
        Partner::A => (t1, t2),
        Partner::B => (t2, t1),
    };

    let private_a = verified_private_result(a.input.as_verified(), table)
        .map_err(|_| CombineError::MissingSegment)?;
    let private_b = verified_private_result(b.input.as_verified(), table)
        .map_err(|_| CombineError::MissingSegment)?;

    let a_flagged = !private_a.failed_checks.is_empty();
    let b_flagged = !private_b.failed_checks.is_empty();

    if (disclosures.a && !a_flagged) || (disclosures.b && !b_flagged) {
        return Err(CombineError::NotFlagged);
    }

    let mut flagged = Vec::with_capacity(2);
    if a_flagged {
        flagged.push(Partner::A);
    }
    if b_flagged {
        flagged.push(Partner::B);
    }

    let a_disclosed = a_flagged && (a.disclosure == DisclosureChoice::Disclose || disclosures.a);
    let b_disclosed = b_flagged && (b.disclosure == DisclosureChoice::Disclose || disclosures.b);
    let a_ready = !a_flagged || a_disclosed;
    let b_ready = !b_flagged || b_disclosed;
    let held = !(a_ready && b_ready);

    let mut disclosed = Vec::new();
    if held {
        if a_disclosed {
            disclosed.push(Partner::A);
        }
        if b_disclosed {
            disclosed.push(Partner::B);
        }
    }

    // Always validate couple report computability (segment + year span) so a held room cannot fail
    // unexpectedly later when disclosed.
    let shared =
        verified_report(a.input.as_verified(), b.input.as_verified(), table).map_err(|err| {
            match err {
                ReportError::MissingSegment(_) => CombineError::MissingSegment,
                ReportError::CheckSetsDiffer { .. } => CombineError::LevelMismatch,
                ReportError::Years(_) => CombineError::YearsSpan,
            }
        })?;

    let plan = verified_marriage_plan(a.input.as_verified(), b.input.as_verified(), table).ok();

    let outcome = if held {
        ReportOutcome::Held
    } else {
        let disclosed_checks: Vec<CheckKind> = CheckKind::ALL
            .into_iter()
            .filter(|k| private_a.failed_checks.contains(k) || private_b.failed_checks.contains(k))
            .collect();
        ReportOutcome::Open {
            report: Box::new(shared),
            disclosed_checks,
            plan: plan.map(Box::new),
        }
    };

    let payload = ReportPayload {
        version: TOKEN_VERSION,
        room_id: a.header.room_id,
        level: a.header.level,
        outcome,
        issued_at: now,
        expires_at,
    };
    scrub_coarse_input(a.input);
    scrub_coarse_input(b.input);
    let report_token = ReportToken::sign(ring.active(), &payload)?;

    Ok(CombineOutput {
        report_token,
        held,
        flagged,
        disclosed,
        private_a,
        private_b,
    })
}

/// Verifies an existing `Open` report token (ignoring expiry) and re-signs it with a fresh expiry.
pub fn refresh(
    ring: &KeyRing,
    token: &ReportToken,
    report_ttl_secs: i64,
    now: UnixSeconds,
) -> Result<ReportToken, CombineError> {
    if report_ttl_secs <= 0 {
        return Err(CombineError::InvalidTtl);
    }
    let expires_at = now
        .checked_add_secs(report_ttl_secs)
        .ok_or(CombineError::InvalidTtl)?;
    let existing = token.verify_for_refresh(ring)?;
    if existing.is_held() {
        return Err(CombineError::HeldNotRefreshable);
    }
    let refreshed = ReportPayload {
        version: TOKEN_VERSION,
        room_id: existing.room_id,
        level: existing.level,
        outcome: existing.outcome,
        issued_at: now,
        expires_at,
    };
    Ok(ReportToken::sign(ring.active(), &refreshed)?)
}
