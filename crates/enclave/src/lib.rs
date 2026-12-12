#![forbid(unsafe_code)]
//! The enclave: the provider that fetches a person's records, and the secrets it handles.
//!
//! Nothing here writes a file, logs, or serializes a secret or a scrape (decision 3). Every
//! secret and scrape buffer is zeroed on drop.

pub mod provider;
pub mod secret;

pub use provider::fake::{DEFAULT_TIMEOUT, FakeProvider, PERSONAS};
pub use provider::scrape::{
    Answers, Arrears, Check, ConvertError, IncomeStatement, NATIONAL_PENSION_EMPLOYEE_BP, Scrape,
    ScrapedArrears, ScrapedSex, ScrapedYear, VerifiedInput, YearFigures, Years, YearsError,
    national_pension_employee_bp, to_verified_input,
};
pub use provider::{
    AuthMethod, BoxFuture, CivilDate, Handle, Pending, Provider, ProviderError, TaxYears,
};
pub use secret::{BirthDate, Carrier, Identity, Secret};
