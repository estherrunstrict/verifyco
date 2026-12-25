#![forbid(unsafe_code)]
//! The enclave: provider, sessions, sealed partner tokens, signed report tokens, and keys.
//!
//! Nothing here writes a file, logs, or serializes a secret or a scrape (decision 3). Every
//! secret, key, and scrape buffer is zeroed on drop.

pub mod combine;
pub mod keys;
pub mod provider;
pub mod secret;
pub mod session;
pub mod statement;
pub mod token;

pub use combine::{
    CombineError, CombineOutput, DEFAULT_REPORT_TTL_SECS, Disclosures, combine, refresh,
};
pub use engine::{Arrears, Check, CheckKind, InputError, VerifiedInput, YearFigures, Years};
pub use keys::{
    AttestationDocument, AttestationError, AttestationNonce, AttestationPolicy, EnclaveKeys,
    KeyError, KeyId, KeyRing, PinnedKey, PinnedPcrs, verify_attestation,
};
pub use provider::codef::{
    CODEF_DEMO_API_BASE, CODEF_OAUTH_BASE, CODEF_PROD_API_BASE, CODEF_SANDBOX_API_BASE,
    CodefConfig, CodefCredentials, CodefEnv, CodefProvider, DEFAULT_CODEF_POLL_INTERVAL,
    DEFAULT_CODEF_TIMEOUT, StepProgress,
};
pub use provider::codef_products::CALLS_PER_PARTNER_THREE_YEARS;
pub use provider::fake::{DEFAULT_TIMEOUT, FakeProvider, PERSONAS};
pub use provider::scrape::{
    Answers, ConvertError, IncomeStatement, NATIONAL_PENSION_EMPLOYEE_BP, Scrape, ScrapedArrears,
    ScrapedSex, ScrapedYear, national_pension_employee_bp, to_verified_input,
};
pub use provider::{
    AuthMethod, BoxFuture, CivilDate, Handle, Pending, Provider, ProviderError, TaxYears,
};
pub use secret::{BirthDate, Carrier, Identity, Secret};
pub use session::{
    AuthPoll, Clock, DEFAULT_MAX_SESSIONS, DEFAULT_SESSION_TTL_SECS, FinishPreview, NhisGapSignal,
    PersonalBand, PersonalFactSummary, PersonalRateBand, PersonalYearSummary, SessionError,
    SessionId, SessionLimits, SessionPhase, SessionPrefill, SessionSnapshot, SessionSpec,
    SessionStore, SystemClock,
};
pub use statement::{StatementError, StatementKind, StatementSummary, parse_statement_in_memory};
pub use token::{
    CoarseError, CoarseInput, DisclosureChoice, OpenedPartnerToken, Partner, PartnerHeader,
    PartnerToken, ReportOutcome, ReportPayload, ReportToken, RoomId, TOKEN_VERSION, TokenError,
    UnixSeconds, VerifiedBase, VerifiedLevel, VerifiedModule,
};
