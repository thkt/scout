#[cfg(feature = "js-rendering")]
mod binary;
#[cfg(feature = "js-rendering")]
mod connection;
#[cfg(feature = "js-rendering")]
pub(in crate::fetch) mod launch;
#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
mod proxy;

use super::FetchError;

#[cfg(feature = "js-rendering")]
pub(super) use connection::InitialDocument;

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
#[derive(Debug, thiserror::Error)]
pub(super) enum BrowserError {
    #[error(
        "Lightpanda not found. Install Lightpanda 1.0.11 from https://github.com/lightpanda-io/browser/releases/tag/1.0.11 and put lightpanda on PATH, or set SCOUT_LIGHTPANDA to the executable path"
    )]
    NotFound,
    #[cfg(feature = "js-rendering")]
    #[error("cannot open SCOUT_LIGHTPANDA executable: {0}")]
    LightpandaUnavailable(String),
    #[error("browser failed: {0}")]
    ProcessFailed(String),
    #[error("browser rendering did not finish")]
    TimedOut,
    #[error("browser cancelled by signal")]
    Cancelled,
}

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
impl From<BrowserError> for FetchError {
    fn from(e: BrowserError) -> Self {
        match e {
            #[cfg(feature = "js-rendering")]
            BrowserError::LightpandaUnavailable(_) => Self::BrowserNotFound(e.to_string()),
            BrowserError::NotFound => Self::BrowserNotFound(e.to_string()),
            BrowserError::ProcessFailed(msg) => Self::BrowserFailed(msg),
            BrowserError::TimedOut | BrowserError::Cancelled => Self::Timeout(e.to_string()),
        }
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use crate::classify::Classify;
    use crate::envelope::ErrorCode;

    #[test]
    fn fallback_warning_and_forced_render_have_distinct_diagnostics() {
        let install = "Lightpanda not found. Install Lightpanda 1.0.11 from https://github.com/lightpanda-io/browser/releases/tag/1.0.11 and put lightpanda on PATH, or set SCOUT_LIGHTPANDA to the executable path";
        struct Case {
            inner: BrowserError,
            warning: &'static str,
            debug: &'static str,
            forced: String,
            code: ErrorCode,
            hint: Option<&'static str>,
        }
        for case in [
            Case {
                inner: BrowserError::NotFound,
                warning: install,
                debug: "NotFound",
                forced: format!("browser not available: {install}"),
                code: ErrorCode::UsageError,
                hint: None,
            },
            Case {
                inner: BrowserError::ProcessFailed("frame missing".into()),
                warning: "browser failed: frame missing",
                debug: "ProcessFailed(\"frame missing\")",
                forced: "browser rendering failed: frame missing".into(),
                code: ErrorCode::IoError,
                hint: None,
            },
            Case {
                inner: BrowserError::TimedOut,
                warning: "browser rendering did not finish",
                debug: "TimedOut",
                forced: "fetch timed out: browser rendering did not finish".into(),
                code: ErrorCode::Timeout,
                hint: Some("Retry after a longer delay"),
            },
            Case {
                inner: BrowserError::Cancelled,
                warning: "browser cancelled by signal",
                debug: "Cancelled",
                forced: "fetch timed out: browser cancelled by signal".into(),
                code: ErrorCode::Timeout,
                hint: Some("Retry after a longer delay"),
            },
        ] {
            assert_eq!(case.inner.to_string(), case.warning);
            assert_eq!(format!("{:?}", case.inner), case.debug);
            let error = FetchError::from(case.inner);
            assert_eq!(error.to_string(), case.forced);
            let classification = error.classify();
            assert_eq!(classification.kind, case.code);
            assert_eq!(classification.next_step.as_deref(), case.hint);
        }
    }
}
