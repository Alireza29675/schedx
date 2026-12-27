//! Typed errors that decide the process exit code (and the HTTP status in
//! the dashboard API). Anything that is not a [`SchedxError`] is internal.

use std::fmt;

/// Error classes. The numeric exit codes are a stable public interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Internal,
    Usage,
    NotFound,
    Schedule,
    Security,
    Backend,
    /// schedx worked, but the job it ran did not succeed.
    JobFailed,
    /// The job is already running.
    Busy,
    /// Only in the dashboard API: the token is missing or wrong.
    Unauthorized,
}

impl Kind {
    pub fn exit_code(self) -> u8 {
        match self {
            Self::Internal => 1,
            Self::Usage => 2,
            Self::NotFound => 3,
            Self::Schedule => 4,
            Self::Security | Self::Unauthorized => 5,
            Self::Backend => 6,
            Self::JobFailed => 7,
            Self::Busy => 8,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Usage => "usage",
            Self::NotFound => "not_found",
            Self::Schedule => "invalid_schedule",
            Self::Security => "security",
            Self::Backend => "backend_unavailable",
            Self::JobFailed => "job_failed",
            Self::Busy => "already_running",
            Self::Unauthorized => "unauthorized",
        }
    }
}

#[derive(Debug)]
pub struct SchedxError {
    pub kind: Kind,
    pub message: String,
}

impl fmt::Display for SchedxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SchedxError {}

pub fn new(kind: Kind, message: impl Into<String>) -> anyhow::Error {
    SchedxError {
        kind,
        message: message.into(),
    }
    .into()
}

/// Classify any error by the first typed error in its chain.
pub fn kind_of(err: &anyhow::Error) -> Kind {
    if let Some(e) = err.downcast_ref::<SchedxError>() {
        return e.kind;
    }
    err.chain()
        .find_map(|cause| cause.downcast_ref::<SchedxError>())
        .map_or(Kind::Internal, |e| e.kind)
}

/// `fail!(Usage, "bad {thing}")` — return early with a typed error.
#[macro_export]
macro_rules! fail {
    ($kind:ident, $($arg:tt)*) => {
        return Err($crate::error::new($crate::error::Kind::$kind, format!($($arg)*)))
    };
}
