use std::fmt;

#[cfg(feature = "runtime")]
use crate::bindings::aomi::package::types::HostError;

/// The fixed host error codes of CONTRACT.md §9.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    PackageTimeout,
    PackageMemory,
    PackageTrap,
    ResultTooLarge,
    AttachmentInvalid,
    HttpHostNotAllowed,
    HttpNotGranted,
    HttpRedirectRefused,
    HttpLimit,
    HttpPaced,
    ChainNotAllowed,
    ChainMethodNotAllowed,
    ViewUnsupported,
    ChainReadLimit,
    ChainReadFailed,
    SecretMissing,
    SecretNotRevealable,
    ContinueInDm,
    PreparedNotDeclared,
    PreparedFieldForbidden,
    EvidenceInvalid,
    SignNotDeclared,
    ContinuationInvalid,
    PackageOff,
    /// The release's component could not be fetched; a later call retries.
    PackageUnavailable,
    ContractMismatch,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PackageTimeout => "package_timeout",
            Self::PackageMemory => "package_memory",
            Self::PackageTrap => "package_trap",
            Self::ResultTooLarge => "result_too_large",
            Self::AttachmentInvalid => "attachment_invalid",
            Self::HttpHostNotAllowed => "http_host_not_allowed",
            Self::HttpNotGranted => "http_not_granted",
            Self::HttpRedirectRefused => "http_redirect_refused",
            Self::HttpLimit => "http_limit",
            Self::HttpPaced => "http_paced",
            Self::ChainNotAllowed => "chain_not_allowed",
            Self::ChainMethodNotAllowed => "chain_method_not_allowed",
            Self::ViewUnsupported => "view_unsupported",
            Self::ChainReadLimit => "chain_read_limit",
            Self::ChainReadFailed => "chain_read_failed",
            Self::SecretMissing => "secret_missing",
            Self::SecretNotRevealable => "secret_not_revealable",
            Self::ContinueInDm => "continue_in_dm",
            Self::PreparedNotDeclared => "prepared_not_declared",
            Self::PreparedFieldForbidden => "prepared_field_forbidden",
            Self::EvidenceInvalid => "evidence_invalid",
            Self::SignNotDeclared => "sign_not_declared",
            Self::ContinuationInvalid => "continuation_invalid",
            Self::PackageOff => "package_off",
            Self::PackageUnavailable => "package_unavailable",
            Self::ContractMismatch => "contract_mismatch",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A host refusal. It displays as the one line the model sees: `[code] message`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: ErrorCode,
    pub message: String,
}

impl Error {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[cfg(feature = "runtime")]
impl From<Error> for HostError {
    fn from(error: Error) -> Self {
        Self {
            code: error.code.as_str().to_owned(),
            message: error.message,
        }
    }
}
