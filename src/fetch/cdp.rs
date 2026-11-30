#[cfg(feature = "js-rendering")]
mod connection;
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

use super::FetchError;
#[cfg(feature = "js-rendering")]
use super::ssrf::{self, ValidatedUrl};
#[cfg(feature = "js-rendering")]
use launch::{parse_ws_url_from_lines, resolve_browser_binary, spawn_chromium_pgroup};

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
const BROWSER_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(feature = "js-rendering")]
pub(super) async fn fetch_with_cdp(
    url: &ValidatedUrl,
    resolver: Arc<dyn ssrf::DnsResolver>,
    cancel: &watch::Sender<bool>,
) -> Result<String, BrowserError> {
    let browser_path = resolve_browser_binary()?;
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

    let ws_url = match timeout(CDP_TIMEOUT, parse_ws_url_from_lines(reader)).await {
        Ok(Ok(url)) => url,
        Ok(Err(e)) => {
            process.reap().await;
            return Err(e);
        }
        Err(_) => {
            process.reap().await;
            return Err(BrowserError::TimedOut);
        }
    };

    let connect_result = connection::Connection::connect(&ws_url, resolver).await;
    let mut browser = match connect_result {
        Ok(browser) => browser,
        Err(error) => {
            process.reap().await;
            return Err(error);
        }
    };

    let mut rx = cancel.subscribe();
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
    process.reap().await;

    result
}

#[cfg(all(test, feature = "js-rendering"))]
mod cdp_integration_tests;
