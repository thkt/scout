use serde::Serialize;
use std::borrow::Cow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Markdown,
    Json,
    #[cfg(test)]
    Both,
}

impl Format {
    pub(crate) fn json(self, render: impl FnOnce() -> serde_json::Value) -> serde_json::Value {
        if self == Self::Markdown {
            serde_json::Value::Null
        } else {
            render()
        }
    }

    pub(crate) fn markdown(self, render: impl FnOnce() -> String) -> String {
        if self == Self::Json {
            String::new()
        } else {
            render()
        }
    }
}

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
    DecodeUncertain,
    AccessWall,
    TextInImages,
    PdfTextGarbled,
    PdfRangeIncomplete,
    DoiMismatch,
    Paywall,
    PartialContent,
    EmptyContent,
    EmptyMain,
    JsRequired,
    RedirectNotice,
    ContentMismatch,
    InvisibleControls,
    SuspiciousInstructions,
    ArchivedCopy,
    OpenAccessCopy,
}

#[derive(Debug, Default, Serialize)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Degradation {
    notes: Vec<Cow<'static, str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    degraded_reasons: Vec<DegradedReason>,
}

impl Degradation {
    pub(crate) fn push(&mut self, message: impl Into<Cow<'static, str>>, reason: DegradedReason) {
        self.notes.push(message.into());
        self.degraded_reasons.push(reason);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub(crate) fn notes(&self) -> &[Cow<'static, str>] {
        &self.notes
    }

    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (Vec<Cow<'static, str>>, Vec<DegradedReason>) {
        (self.notes, self.degraded_reasons)
    }
}

#[derive(Debug, Serialize)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct CommandOutput {
    #[serde(skip)]
    markdown: String,
    data: serde_json::Value,
    pub(crate) degraded: bool,
    #[serde(flatten)]
    degradation: Degradation,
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
            data,
            degraded: !degradation.is_empty(),
            degradation,
        }
    }

    pub(crate) fn sort_data_keys(&mut self) {
        self.data.sort_all_objects();
    }

    pub(crate) fn render(self, json_mode: bool) -> String {
        if json_mode {
            to_json_line(&self)
        } else {
            self.markdown
        }
    }
}

#[cfg(test)]
impl CommandOutput {
    pub(crate) fn markdown(&self) -> &str {
        &self.markdown
    }

    pub(crate) fn data(&self) -> &serde_json::Value {
        &self.data
    }

    pub(crate) fn degraded_reasons(&self) -> &[DegradedReason] {
        &self.degradation.degraded_reasons
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(test, derive(PartialEq, Eq, clap::ValueEnum))]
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

pub(crate) fn to_json_line<T: Serialize>(envelope: &T) -> String {
    serde_json::to_string(envelope).expect("envelope is Serialize")
}

#[cfg(test)]
mod tests;
