use std::error::Error;
use std::fmt;
use std::time::Duration;

use tracing::warn;

use crate::brave::client::BraveError;
use crate::classify::Classification;
use crate::envelope::{Degradation, DegradedReason, ErrorCode};
use crate::fetch::FetchError;
use crate::github;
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
    /// Shared construction path. `retryable` is derived from `kind` so the
    /// public exit-code/JSON contract cannot drift between callers.
    fn new(kind: ErrorCode, msg: impl Into<String>) -> Self {
        Self {
            message: msg.into(),
            kind,
            next_step: None,
            candidates: Vec::new(),
        }
    }

    pub(super) fn user_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::UsageError, msg)
    }

    /// External tool / IO failure outside scout's invariants (e.g. headless
    /// browser CDP error). Maps to `ErrorCode::IoError` (exit 74 EX_IOERR).
    /// scout-side schema bugs route through `Classification::new(Internal)`
    /// in each backend's `classify()` instead.
    pub(super) fn io_error(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::IoError, msg)
    }

    /// scout-side invariant violation (e.g. a `serde_json::to_value` failure on
    /// a type scout itself controls). Maps to `ErrorCode::Internal` (exit 70
    /// EX_SOFTWARE), the sibling of `io_error`.
    /// Lets handlers propagate serialize failures via `?` through the JSON error
    /// envelope instead of `.expect()` panicking and bypassing it.
    pub(super) fn internal_bug(msg: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, msg)
    }

    /// Timeout (request-level or transport-level). Maps to `ErrorCode::Timeout`
    /// (exit 124, GNU coreutils `timeout`) per ADR-0002. Retryable like
    /// `transient`, but separated so caller scripts/agents can apply a longer
    /// backoff than for rate-limit / 5xx temp failures.
    ///
    /// `label` names what ran out of `budget`, such as a command name.
    pub(super) fn timeout(label: &str, budget: Duration) -> Self {
        Self::new(
            ErrorCode::Timeout,
            format!("{label} timed out after {}s", budget.as_secs()),
        )
    }

    /// Build a `ScoutError` from a backend-emitted [`Classification`] paired
    /// with the variant's `Display` message. Used by `From<XxxError>` impls
    /// so the classification logic stays co-located with each error variant.
    fn from_classification(c: Classification, msg: impl Into<String>) -> Self {
        let mut err = Self::new(c.kind, msg);
        err.next_step = c.next_step;
        err
    }

    /// Attach correction candidates per ADR-0010 `error.candidates` (e.g., typo suggestions).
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

    /// Plain message without next_step / retry hints. Use for JSON `error.message`
    /// where `error.next_step` and `error.retryable` are surfaced separately.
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

// `From<XxxError>` impls delegate to each backend's `classify()` so the
// ADR-0011 priority decision stays exhaustiveness-checked next to the variant.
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
            // The public note includes only the fixed section name.
            degradation.push(format!("Could not fetch {label}"), reason);
            Vec::new()
        })
    }
}

#[cfg(test)]
mod classification_tests;
#[cfg(test)]
mod exit_code_tests;
