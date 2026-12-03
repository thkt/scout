mod binary;
#[cfg(feature = "js-rendering")]
mod connection;
#[cfg(feature = "js-rendering")]
mod launch;
#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
mod proxy;

#[cfg(feature = "js-rendering")]
use std::mem::DropGuard;
#[cfg(feature = "js-rendering")]
use std::path::Path;
#[cfg(feature = "js-rendering")]
use std::sync::Arc;
#[cfg(feature = "js-rendering")]
use std::time::Duration;

#[cfg(feature = "js-rendering")]
use tokio::sync::watch;
#[cfg(feature = "js-rendering")]
use tokio::time::timeout;
#[cfg(feature = "js-rendering")]
use tracing::warn;

#[cfg(feature = "js-rendering")]
use super::BROWSER_CLOSE_TIMEOUT;
use super::FetchError;
#[cfg(feature = "js-rendering")]
use super::ssrf::{self, ValidatedUrl};
#[cfg(feature = "js-rendering")]
use launch::spawn_chromium_pgroup;

#[cfg_attr(not(feature = "js-rendering"), allow(dead_code))]
#[derive(Debug, thiserror::Error)]
pub(super) enum BrowserError {
    #[error("Chrome/Chromium not found. Install Chrome or set PATH to include chromium")]
    NotFound,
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
            BrowserError::NotFound => Self::BrowserNotFound(e.to_string()),
            BrowserError::ProcessFailed(msg) => Self::BrowserFailed(msg),
            BrowserError::TimedOut | BrowserError::Cancelled => Self::Timeout(e.to_string()),
        }
    }
}

#[cfg(feature = "js-rendering")]
pub(crate) const CDP_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(feature = "js-rendering")]
pub(super) async fn fetch_with_cdp(
    url: &ValidatedUrl,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
) -> Result<String, BrowserError> {
    let browser_path = binary::resolve_browser_binary()?;
    fetch_with_cdp_with(url, &browser_path, resolver, cancel).await
}

#[cfg(feature = "js-rendering")]
pub(super) async fn fetch_with_cdp_with(
    url: &ValidatedUrl,
    browser_path: &Path,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
) -> Result<String, BrowserError> {
    let (proxy_port, proxy_task) =
        proxy::spawn_ssrf_proxy(Arc::clone(&resolver), cancel.subscribe())
            .await
            .map_err(|e| BrowserError::ProcessFailed(format!("spawn SSRF proxy: {e}")))?;

    let _abort_proxy_after_chromium_drops = DropGuard::new(proxy_task, |task| task.abort());

    let (mut process, reader) = spawn_chromium_pgroup(browser_path, proxy_port)?;

    let mut connection = connection::Connection::from_announcement(reader, resolver).await;
    let mut rx;
    let result = match connection {
        Err(error) => Err(error),
        Ok(ref mut browser) => {
            rx = cancel.subscribe();
            let result = tokio::select! {
                biased;
                _ = rx.wait_for(|&cancelled| cancelled) => Err(BrowserError::Cancelled),
                r = timeout(CDP_TIMEOUT, browser.navigate(url)) => {
                    r.unwrap_or(Err(BrowserError::TimedOut))
                }
            };

            match timeout(BROWSER_CLOSE_TIMEOUT, browser.close()).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => warn!(error = ?e, "CDP browser.close() returned error"),
                Err(_) => warn!(
                    timeout_secs = BROWSER_CLOSE_TIMEOUT.as_secs(),
                    "CDP browser.close() exceeded timeout; falling back to process group cleanup"
                ),
            }
            result
        }
    };
    process.reap().await;

    result
}

#[cfg(all(test, feature = "js-rendering"))]
mod cdp_integration_tests;

#[cfg(test)]
mod diagnostic_tests {
    use super::*;
    use crate::classify::Classify;
    use crate::envelope::ErrorCode;

    #[test]
    fn fallback_warning_and_forced_render_have_distinct_diagnostics() {
        let install = "Chrome/Chromium not found. Install Chrome or set PATH to include chromium";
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
