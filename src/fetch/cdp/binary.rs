use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use rustix::fs::{Access, access};

use super::BrowserError;

pub(super) fn resolve_browser_binary() -> Result<PathBuf, BrowserError> {
    if let Some(path) = env::var_os("SCOUT_LIGHTPANDA") {
        return fs::canonicalize(path)
            .map_err(|e| BrowserError::LightpandaUnavailable(e.to_string()));
    }
    env::var_os("PATH")
        .and_then(|path| find_lightpanda(&path))
        .ok_or(BrowserError::NotFound)
}

fn find_lightpanda(path: &OsStr) -> Option<PathBuf> {
    env::split_paths(path)
        .map(|dir| dir.join("lightpanda"))
        .find(|file| file.is_file() && access(file, Access::EXEC_OK).is_ok())
        .and_then(|file| fs::canonicalize(file).ok())
}

#[cfg(test)]
mod browser_binary_tests;
