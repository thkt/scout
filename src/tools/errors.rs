use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::time::Duration;

use serde::Serialize;
use tracing::warn;

#[cfg(test)]
use crate::brave::client::BraveError;
use crate::classify::{Classification, Classify};
use crate::envelope::{Degradation, DegradedReason, ErrorCode, to_json_line};
#[cfg(test)]
use crate::fetch::FetchError;
use crate::github;
use crate::search::Provider;
use crate::signals::InterruptSignal;
#[cfg(test)]
use crate::slack::SlackError;

#[derive(Debug, Serialize)]
pub(crate) struct ScoutError {
    code: ErrorCode,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_step: Option<Cow<'static, str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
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
    fn new(class: impl Into<Classification>, msg: impl Into<String>) -> Self {
        let class = class.into();
        Self {
            message: msg.into(),
            code: class.kind,
            next_step: class.next_step,
            candidates: Vec::new(),
        }
    }

    pub(crate) fn user_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::UsageError, msg)
    }

    pub(super) fn missing_search_keys() -> Self {
        Self::new(
            Classification::from(ErrorCode::UsageError).with_hint(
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

    pub(super) fn with_candidates(mut self, candidates: Vec<String>) -> Self {
        self.candidates = candidates;
        self
    }

    pub(crate) fn exit_code(&self) -> u8 {
        self.code.exit_code()
    }

    pub(crate) fn retryable(&self) -> bool {
        self.code.is_retryable()
    }

    pub(crate) fn json_line(&self) -> String {
        #[derive(Serialize)]
        enum Envelope<'a> {
            #[serde(rename = "error")]
            Error {
                #[serde(flatten)]
                details: &'a ScoutError,
                retryable: bool,
            },
        }
        to_json_line(&Envelope::Error {
            details: self,
            retryable: self.retryable(),
        })
    }

    #[cfg(test)]
    pub(crate) fn error_kind(&self) -> ErrorCode {
        self.code
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    #[cfg(test)]
    pub(crate) fn next_step(&self) -> Option<&str> {
        self.next_step.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn candidates(&self) -> &[String] {
        &self.candidates
    }
}

impl From<InterruptSignal> for ScoutError {
    fn from(signal: InterruptSignal) -> Self {
        let code = match signal {
            InterruptSignal::Sigint => ErrorCode::InterruptedSigint,
            #[cfg(unix)]
            InterruptSignal::Sigterm => ErrorCode::InterruptedSigterm,
        };
        Self::new(code, format!("interrupted ({signal})"))
    }
}

impl<E: Classify> From<E> for ScoutError {
    fn from(error: E) -> Self {
        Self::new(error.classify(), error.to_string())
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
