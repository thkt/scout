use std::path::{Path, PathBuf};
use std::process::Command;

use super::BrowserError;

#[cfg(feature = "js-rendering")]
pub(super) fn resolve_browser_binary() -> Result<PathBuf, BrowserError> {
    #[cfg(target_os = "macos")]
    let candidates = [
        "chromium",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
    ];
    #[cfg(not(target_os = "macos"))]
    let candidates = [
        "google-chrome-stable",
        "google-chrome",
        "chromium-browser",
        "chromium",
    ];
    resolve_browser_binary_from(&candidates)
}

fn resolve_browser_binary_from(candidates: &[impl AsRef<Path>]) -> Result<PathBuf, BrowserError> {
    for candidate in candidates {
        let path = candidate.as_ref();
        if path.is_absolute() {
            if path.exists() {
                return Ok(path.to_owned());
            }
        } else if let Ok(output) = Command::new("which").arg(path).output()
            && output.status.success()
        {
            let path = String::from_utf8_lossy(&output.stdout);
            return Ok(PathBuf::from(path.trim()));
        }
    }
    Err(BrowserError::NotFound)
}

#[cfg(test)]
mod browser_binary_tests;
