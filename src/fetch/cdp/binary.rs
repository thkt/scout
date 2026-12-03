use std::path::{Path, PathBuf};
use std::process::Command;

use super::BrowserError;

#[cfg(feature = "js-rendering")]
pub(super) fn resolve_browser_binary() -> Result<PathBuf, BrowserError> {
    #[cfg(target_os = "macos")]
    let path_commands: &[&str] = &["chromium"];
    #[cfg(not(target_os = "macos"))]
    let path_commands: &[&str] = &[
        "google-chrome-stable",
        "google-chrome",
        "chromium-browser",
        "chromium",
    ];

    #[cfg(target_os = "macos")]
    let known_paths: &[&Path] = &[
        Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
        Path::new("/Applications/Chromium.app/Contents/MacOS/Chromium"),
    ];
    #[cfg(not(target_os = "macos"))]
    let known_paths: &[&Path] = &[];

    resolve_browser_binary_from(path_commands, known_paths)
}

fn resolve_browser_binary_from(
    path_commands: &[&str],
    known_paths: &[&Path],
) -> Result<PathBuf, BrowserError> {
    for cmd in path_commands {
        if let Ok(output) = Command::new("which").arg(cmd).output()
            && output.status.success()
        {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            return Ok(PathBuf::from(path));
        }
    }

    for path in known_paths {
        if path.exists() {
            return Ok(path.to_path_buf());
        }
    }

    Err(BrowserError::NotFound)
}

#[cfg(test)]
mod browser_binary_tests;
