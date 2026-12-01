use serde::Serialize;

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
    ParallelSearchFailed,
    SlackThreadTruncated,
    SlackUsersCapped,
    SlackOutputTruncated,
    SlackLookupFailed,
    DecodeUncertain,
}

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

    pub(crate) fn add_note(&mut self, note: String) {
        self.notes.push(note);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub(crate) fn notes(&self) -> &[String] {
        &self.notes
    }

    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (Vec<String>, Vec<DegradedReason>) {
        (self.notes, self.reasons)
    }
}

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

    pub(crate) fn is_retryable(self) -> bool {
        matches!(self, Self::TempFailure | Self::Timeout)
    }
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct SuccessEnvelope {
    data: serde_json::Value,
    degraded: bool,
    notes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    degraded_reasons: Vec<DegradedReason>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ErrorEnvelope<'a> {
    pub(crate) error: ErrorPayload<'a>,
}

pub(crate) fn to_json_line<T: Serialize>(envelope: &T) -> String {
    serde_json::to_string(envelope).expect("envelope is Serialize")
}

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
