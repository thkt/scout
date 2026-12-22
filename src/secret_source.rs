#[cfg(test)]
use futures_util::future::{BoxFuture, ready};
use std::env;
use std::future::Future;
use std::io;
use std::process::Output;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;
use tracing::{debug, warn};

use crate::classify::{Classification, Classify};
use crate::envelope::ErrorCode;
use crate::redacted::Redacted;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const SECURITY_BIN: &str = "/usr/bin/security";
const NO_KEYCHAIN_VAR: &str = "SCOUT_NO_KEYCHAIN";
const SECURITY_ITEM_NOT_FOUND_EXIT: i32 = 44;

const KEY: &str = "PARALLEL_API_KEY";

#[derive(Debug, thiserror::Error)]
#[error("Parallel credential lookup failed for {KEY}: {reason}")]
pub(crate) struct SecretLookupError {
    reason: String,
}

impl Classify for SecretLookupError {
    fn classify(&self) -> Classification {
        ErrorCode::IoError.into()
    }
}

impl SecretLookupError {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
pub(crate) type SecretSource =
    Box<dyn Fn() -> BoxFuture<'static, Result<Option<Redacted>, SecretLookupError>> + Send + Sync>;

#[derive(Default)]
pub(crate) struct Secrets {
    #[cfg(test)]
    pub(crate) source: Option<SecretSource>,
}

impl Secrets {
    pub(crate) async fn fetch(&self) -> Result<Option<Redacted>, SecretLookupError> {
        #[cfg(test)]
        if let Some(source) = &self.source {
            return source().await;
        }
        resolve(
            |key| env::var(key).ok(),
            cfg!(target_os = "macos"),
            |mut command| command.output(),
        )
        .await
    }
}

#[cfg(test)]
pub(crate) fn fixed_key(value: Option<&'static str>) -> SecretSource {
    Box::new(move || Box::pin(ready(Ok(value.and_then(Redacted::new)))))
}

async fn resolve<Fut: Future<Output = io::Result<Output>>>(
    env_reader: impl Fn(&str) -> Option<String>,
    keychain_supported: bool,
    run: impl FnOnce(Command) -> Fut,
) -> Result<Option<Redacted>, SecretLookupError> {
    if let Some(secret) = env_reader(KEY).and_then(Redacted::new) {
        return Ok(Some(secret));
    }

    let name = KEY;
    if !keychain_supported || env_reader(NO_KEYCHAIN_VAR).is_some_and(|v| v.trim() == "1") {
        return Ok(None);
    }
    let args = ["find-generic-password", "-s", name, "-w"];
    let mut command = Command::new(SECURITY_BIN);
    command.args(args).kill_on_drop(true);
    let reason = match timeout(LOOKUP_TIMEOUT, run(command)).await {
        Ok(Ok(output)) if output.status.success() => {
            if let Some(key) = String::from_utf8(output.stdout)
                .ok()
                .and_then(Redacted::new)
            {
                return Ok(Some(key));
            }
            "Keychain returned an empty or invalid key".into()
        }
        Ok(Ok(output)) => {
            let code = output.status.code().unwrap_or(-1);
            if code == SECURITY_ITEM_NOT_FOUND_EXIT {
                debug!(secret = name, code, "no keychain item; stderr withheld");
                return Ok(None);
            } else {
                warn!(
                    secret = name,
                    code, "keychain lookup failed; stderr withheld"
                );
            }
            format!("credential command exited with code {code}")
        }
        Ok(Err(e)) => {
            warn!(secret = name, error = %e, "keychain lookup could not start");
            "credential command could not start".into()
        }
        Err(_) => {
            let seconds = LOOKUP_TIMEOUT.as_secs();
            warn!(secret = name, "keychain lookup timed out after {seconds}s");
            format!("credential command timed out after {seconds}s")
        }
    };

    Err(SecretLookupError::new(reason))
}

#[cfg(test)]
mod tests;
