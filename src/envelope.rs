//! Output envelopes governed by ADR-0010 and typed degradation reasons by ADR-0003.

use serde::Serialize;

/// Typed JSON degradation reasons; callers need not parse free-form notes.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum DegradedReason {
    IssuesFetchFailed,
    PullsFetchFailed,
    ReleasesFetchFailed,
    ReadmeFetchFailed,
    ReadmeBlobFetchFailed,
    ReadmeDecodeFailed,
    UrlFetchFailed,
    ReadabilityFallback,
    BraveSearchFailed,
    SlackThreadTruncated,
    SlackUsersCapped,
    SlackOutputTruncated,
    SlackLookupFailed,
    DecodeUncertain,
}

/// Private fields and [`Degradation::push`] keep notes paired with reasons.
#[derive(Debug, Default)]
pub(crate) struct Degradation {
    notes: Vec<String>,
    reasons: Vec<DegradedReason>,
}

impl Degradation {
    pub(crate) fn push(&mut self, message: String, reason: DegradedReason) {
        self.notes.push(message);
        self.reasons.push(reason);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.reasons.is_empty()
    }

    pub(crate) fn notes(&self) -> &[String] {
        &self.notes
    }

    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (Vec<String>, Vec<DegradedReason>) {
        (self.notes, self.reasons)
    }
}

/// Handler output for Markdown or JSON. Private fields keep the degraded flag
/// consistent with notes and reasons through [`Self::with_degradation`].
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct CommandOutput {
    markdown: String,
    envelope: SuccessEnvelope,
}

impl CommandOutput {
    pub(crate) fn ok(markdown: String, data: serde_json::Value) -> Self {
        Self::with_degradation(markdown, data, Degradation::default())
    }

    pub(crate) fn with_degradation(
        markdown: String,
        data: serde_json::Value,
        degradation: Degradation,
    ) -> Self {
        Self {
            markdown,
            envelope: SuccessEnvelope {
                data,
                degraded: !degradation.is_empty(),
                notes: degradation.notes,
                degraded_reasons: degradation.reasons,
            },
        }
    }

    pub(crate) fn into_markdown(self) -> String {
        self.markdown
    }

    pub(crate) fn into_envelope(self) -> SuccessEnvelope {
        self.envelope
    }
}

/// Borrowing accessors for tests; production consumes the output.
#[cfg(test)]
impl CommandOutput {
    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn data(&self) -> &serde_json::Value {
        &self.envelope.data
    }

    pub(crate) fn degraded_reasons(&self) -> &[DegradedReason] {
        &self.envelope.degraded_reasons
    }
}

/// JSON error classification (ADR-0010). `Internal` denotes scout invariants;
/// `Unknown` denotes unclassified failures (ADR-0011). `Timeout` is separate
/// from temporary failures so callers can choose a longer backoff.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[repr(u8)]
pub(crate) enum ErrorCode {
    UsageError = 64,
    DataError = 65,
    NotFound = 66,
    Internal = 70,
    IoError = 74,
    TempFailure = 75,
    Timeout = 124,
    Unknown = 104,
    InterruptedSigint = 130,
    InterruptedSigterm = 143,
}

impl ErrorCode {
    pub(crate) fn exit_code(self) -> u8 {
        self as u8
    }

    /// Derive retryability from the code to keep ScoutError and JSON in sync.
    pub(crate) fn is_retryable(self) -> bool {
        matches!(self, Self::TempFailure | Self::Timeout)
    }
}

/// Success envelope wrapping command output per ADR-0010. `degraded_reasons`
/// (ADR-0003) is additive, so it is omitted from JSON when empty.
#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct SuccessEnvelope {
    data: serde_json::Value,
    degraded: bool,
    notes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    degraded_reasons: Vec<DegradedReason>,
}

/// Error envelope per ADR-0010.
#[derive(Debug, Serialize)]
pub(crate) struct ErrorEnvelope<'a> {
    pub(crate) error: ErrorPayload<'a>,
}

/// Envelope serialization is infallible for these crate-owned payloads;
/// an error would be an invariant violation.
pub(crate) fn to_json_line<T: Serialize>(envelope: &T) -> String {
    serde_json::to_string(envelope).expect("envelope is Serialize")
}

/// Error payload nested under `ErrorEnvelope::error` per ADR-0010.
#[derive(Debug, Serialize)]
pub(crate) struct ErrorPayload<'a> {
    pub(crate) code: ErrorCode,
    pub(crate) message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_step: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    pub(crate) candidates: &'a [String],
    pub(crate) retryable: bool,
}

#[cfg(test)]
mod tests;
