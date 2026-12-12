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
use crate::fetch::converter::evidence::Attempt;
use crate::github::GitHubError;
use crate::search::Provider;
use crate::signals::InterruptSignal;

#[derive(Debug, Serialize)]
pub(crate) struct ScoutError {
    code: ErrorCode,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_step: Option<Cow<'static, str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    candidates: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) attempts: Vec<Attempt>,
}

impl fmt::Display for ScoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(hint) = &self.next_step {
            write!(f, " — {hint}")?;
        }
        if let Some((first, rest)) = self.candidates.split_first() {
            write!(f, " (similar paths: {first:?}")?;
            for candidate in rest {
                write!(f, ", {candidate:?}")?;
            }
            write!(f, ")")?;
        }
        if self.code.is_retryable() {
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
            attempts: Vec::new(),
        }
    }

    pub(crate) fn user_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::UsageError, msg)
    }

    pub(super) fn missing_search_keys() -> Self {
        Self::new(
            ErrorCode::UsageError.with_hint(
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

    pub(super) fn timeout(label: &str, budget: Duration, selected: Option<Provider>) -> Self {
        let seconds = budget.as_secs();
        let timeout = format_args!("{label} timed out after {seconds}s");
        let message = match selected {
            Some(provider) => format!("{provider} {timeout}"),
            None => timeout.to_string(),
        };
        Self::new(ErrorCode::Timeout, message)
    }

    pub(super) fn with_candidates(mut self, candidates: Vec<String>) -> Self {
        self.candidates = candidates;
        self
    }

    pub(crate) fn error_kind(&self) -> ErrorCode {
        self.code
    }

    pub(crate) fn diagnostic_line(&self, json_mode: bool) -> String {
        if !json_mode {
            return format!("error: {self}");
        }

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
            retryable: self.code.is_retryable(),
        })
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    #[cfg(test)]
    pub(crate) fn next_step(&self) -> Option<&str> {
        self.next_step.as_deref()
    }
}

impl From<InterruptSignal> for ScoutError {
    fn from(signal: InterruptSignal) -> Self {
        let (name, code) = signal.diagnostic();
        Self::new(code, format!("interrupted ({name})"))
    }
}

impl<E: Classify> From<E> for ScoutError {
    fn from(error: E) -> Self {
        Self::new(error.classify(), error.to_string())
    }
}

impl Degradation {
    pub(super) fn overview_list<T>(
        &mut self,
        result: Result<Vec<T>, GitHubError>,
        label: &str,
        reason: DegradedReason,
    ) -> Vec<T> {
        result.unwrap_or_else(|e| {
            warn!(%e, "failed to fetch {label}");
            self.push(format!("Could not fetch {label}"), reason);
            Vec::new()
        })
    }
}

#[cfg(test)]
impl ScoutError {
    #[track_caller]
    pub(crate) fn assert_diagnostic(
        &self,
        kind: ErrorCode,
        message: &str,
        hint: Option<&str>,
        candidates: &[&str],
    ) {
        use serde_json::{Value, json};

        self.assert_kind(kind);
        assert_eq!(self.message(), message);
        let (_, tag, retryable) = kind.expected_wire();
        let mut fields = json!({"code": tag, "message": message, "retryable": retryable});
        if let Some(hint) = hint {
            fields["next_step"] = json!(hint);
        }
        if !candidates.is_empty() {
            fields["candidates"] = json!(candidates);
        }
        let actual: Value = serde_json::from_str(&self.diagnostic_line(true)).unwrap();
        assert_eq!(actual, json!({"error": fields}));
    }

    #[track_caller]
    pub(crate) fn assert_kind(&self, kind: ErrorCode) {
        let (exit, _, retryable) = kind.expected_wire();
        let actual = self.error_kind();
        assert_eq!(
            (self.code, actual.exit_code(), actual.is_retryable()),
            (kind, exit, retryable),
            "{self}"
        );
        let mut expected = self.message.clone();
        if let Some(hint) = &self.next_step {
            expected.push_str(" — ");
            expected.push_str(hint);
        }
        if !self.candidates.is_empty() {
            let quoted: Vec<_> = self.candidates.iter().map(|c| format!("{c:?}")).collect();
            expected.push_str(&format!(" (similar paths: {})", quoted.join(", ")));
        }
        if retryable {
            expected.push_str(" (temporary failure; retry may succeed)");
        }
        assert_eq!(self.to_string(), expected);
        assert_eq!(self.diagnostic_line(false), format!("error: {expected}"));
    }
}

#[cfg(test)]
mod classification_tests;
#[cfg(test)]
mod exit_code_tests;
