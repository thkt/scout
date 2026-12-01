use crate::parallel::ParallelError;

use std::error::Error;
use std::fmt;
use std::time::Duration;

use tracing::warn;

use crate::brave::client::BraveError;
use crate::classify::Classification;
use crate::envelope::{Degradation, DegradedReason, ErrorCode};
use crate::fetch::FetchError;
use crate::github;
use crate::search::Provider;
use crate::slack::SlackError;

#[derive(Debug)]
pub(crate) struct ScoutError {
    message: String,
    kind: ErrorCode,
    next_step: Option<String>,
    candidates: Vec<String>,
}

impl fmt::Display for ScoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(hint) = &self.next_step {
            write!(f, " — {hint}")?;
        }
        if self.retryable() {
            write!(f, " (temporary failure; retry may succeed)")?;
        }
        Ok(())
    }
}

impl Error for ScoutError {}

impl ScoutError {
    fn new(kind: ErrorCode, msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            kind,
            next_step: None,
            candidates: Vec::new(),
        }
    }

    pub(crate) fn user_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::UsageError, msg)
    }

    pub(super) fn missing_search_keys() -> Self {
        Self::from_classification(
            Classification::new(ErrorCode::UsageError).with_hint(
                "Set PARALLEL_API_KEY or BRAVE_SEARCH_API_KEY in the environment or macOS Keychain",
            ),
            "Neither PARALLEL_API_KEY nor BRAVE_SEARCH_API_KEY is configured",
        )
    }

    pub(crate) fn io_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::IoError, msg)
    }

    pub(super) fn internal_bug(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, msg)
    }

    pub(super) fn timeout(label: &str, budget: Duration) -> Self {
        Self::new(
            ErrorCode::Timeout,
            format!("{label} timed out after {}s", budget.as_secs()),
        )
    }

    pub(super) fn search_timeout(
        label: &str,
        budget: Duration,
        selected: Option<Provider>,
    ) -> Self {
        match selected {
            Some(provider) => Self::timeout(&format!("{provider} {label}"), budget),
            None => Self::timeout(label, budget),
        }
    }

    fn from_classification(c: Classification, msg: impl Into<String>) -> Self {
        let mut err = Self::new(c.kind, msg);
        err.next_step = c.next_step;
        err
    }

    pub(super) fn with_candidates(mut self, candidates: Vec<String>) -> Self {
        self.candidates = candidates;
        self
    }

    pub(crate) fn exit_code(&self) -> u8 {
        self.kind.exit_code()
    }

    pub(crate) fn retryable(&self) -> bool {
        self.kind.is_retryable()
    }

    pub(crate) fn error_kind(&self) -> ErrorCode {
        self.kind
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn next_step(&self) -> Option<&str> {
        self.next_step.as_deref()
    }

    pub(crate) fn candidates(&self) -> &[String] {
        &self.candidates
    }
}

impl From<crate::signals::InterruptSignal> for ScoutError {
    fn from(signal: crate::signals::InterruptSignal) -> Self {
        use crate::signals::InterruptSignal;
        let code = match signal {
            InterruptSignal::Sigint => ErrorCode::InterruptedSigint,
            #[cfg(unix)]
            InterruptSignal::Sigterm => ErrorCode::InterruptedSigterm,
        };
        Self::new(code, format!("interrupted ({signal})"))
    }
}

impl From<github::GitHubError> for ScoutError {
    fn from(e: github::GitHubError) -> Self {
        let msg = e.to_string();
        Self::from_classification(e.classify(), msg)
    }
}

impl From<FetchError> for ScoutError {
    fn from(e: FetchError) -> Self {
        let msg = e.to_string();
        Self::from_classification(e.classify(), msg)
    }
}

impl From<SlackError> for ScoutError {
    fn from(e: SlackError) -> Self {
        let msg = e.to_string();
        Self::from_classification(e.classify(), msg)
    }
}

impl From<ParallelError> for ScoutError {
    fn from(e: ParallelError) -> Self {
        Self::from_classification(e.classify(), e.to_string())
    }
}

impl From<BraveError> for ScoutError {
    fn from(e: BraveError) -> Self {
        let msg = e.to_string();
        Self::from_classification(e.classify(), msg)
    }
}

pub(super) enum OverviewList {
    Issues,
    Pulls,
    Releases,
}

impl OverviewList {
    pub(super) fn items<T>(
        self,
        result: Result<Vec<T>, github::GitHubError>,
        degradation: &mut Degradation,
    ) -> Vec<T> {
        result.unwrap_or_else(|e| {
            let (label, reason) = match self {
                Self::Issues => ("issues", DegradedReason::IssuesFetchFailed),
                Self::Pulls => ("pull requests", DegradedReason::PullsFetchFailed),
                Self::Releases => ("releases", DegradedReason::ReleasesFetchFailed),
            };
            warn!(%e, "failed to fetch {}", label);
            degradation.push(format!("Could not fetch {label}"), reason);
            Vec::new()
        })
    }
}

#[cfg(test)]
mod classification_tests;
#[cfg(test)]
mod exit_code_tests;
