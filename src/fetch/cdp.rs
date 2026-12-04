#[cfg(feature = "js-rendering")]
mod binary;
#[cfg(feature = "js-rendering")]
mod connection;
#[cfg(feature = "js-rendering")]
pub(in crate::fetch) mod launch;
#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
mod proxy;

use super::FetchError;

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
#[derive(Debug, thiserror::Error)]
pub(super) enum BrowserError {
    #[error(
        "Lightpanda not found. Install Lightpanda 1.0.6 from https://github.com/lightpanda-io/browser/releases/tag/1.0.6 and put lightpanda on PATH, or set SCOUT_LIGHTPANDA to the executable path"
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
        let install = "Lightpanda not found. Install Lightpanda 1.0.6 from https://github.com/lightpanda-io/browser/releases/tag/1.0.6 and put lightpanda on PATH, or set SCOUT_LIGHTPANDA to the executable path";
        for (inner, warning, debug, forced, code, hint) in [
            (
                BrowserError::NotFound,
                install,
                "NotFound",
                format!("browser not available: {install}"),
                ErrorCode::UsageError,
                None,
            ),
            (
                BrowserError::ProcessFailed("frame missing".into()),
                "browser failed: frame missing",
                "ProcessFailed(\"frame missing\")",
                "browser rendering failed: frame missing".into(),
                ErrorCode::IoError,
                None,
            ),
            (
                BrowserError::TimedOut,
                "browser rendering did not finish",
                "TimedOut",
                "fetch timed out: browser rendering did not finish".into(),
                ErrorCode::Timeout,
                Some("Retry after a short delay"),
            ),
            (
                BrowserError::Cancelled,
                "browser cancelled by signal",
                "Cancelled",
                "fetch timed out: browser cancelled by signal".into(),
                ErrorCode::Timeout,
                Some("Retry after a short delay"),
            ),
        ] {
            assert_eq!(inner.to_string(), warning);
            assert_eq!(format!("{inner:?}"), debug);
            let error = FetchError::from(inner);
            assert_eq!(error.to_string(), forced);
            let classification = error.classify();
            assert_eq!(classification.kind, code);
            assert_eq!(classification.next_step.as_deref(), hint);
        }
    }
}
