#[cfg(test)]
use futures_util::future::{BoxFuture, ready};
#[cfg(test)]
use std::collections::HashMap;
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
const GITHUB_CREDENTIAL_LOG_TARGET: &str = "scout::token_source";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credential {
    Brave,
    Parallel,
    GitHub,
}

impl Credential {
    fn env_names(self) -> &'static [&'static str] {
        match self {
            Self::Parallel => &["PARALLEL_API_KEY"],
            Self::Brave => &["BRAVE_SEARCH_API_KEY"],
            Self::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
        }
    }

    fn env_secret<S: Into<String>>(self, read: impl Fn(&str) -> Option<S>) -> Option<Redacted> {
        self.env_names()
            .iter()
            .find_map(|name| Redacted::new(read(name)?))
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{credential:?} credential lookup failed for {name}: {reason}", name = .credential.env_names()[0])]
pub(crate) struct SecretLookupError {
    credential: Credential,
    reason: String,
}

impl Classify for SecretLookupError {
    fn classify(&self) -> Classification {
        ErrorCode::IoError.into()
    }
}

impl SecretLookupError {
    pub(crate) fn new(credential: Credential, reason: impl Into<String>) -> Self {
        Self {
            credential,
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
pub(crate) type SecretSource = Box<
    dyn Fn(Credential) -> BoxFuture<'static, Result<Option<Redacted>, SecretLookupError>>
        + Send
        + Sync,
>;

#[derive(Default)]
pub(crate) struct Secrets {
    #[cfg(test)]
    pub(crate) source: Option<SecretSource>,
}

impl Secrets {
    pub(crate) async fn fetch(
        &self,
        credential: Credential,
    ) -> Result<Option<Redacted>, SecretLookupError> {
        #[cfg(test)]
        if let Some(source) = &self.source {
            return source(credential).await;
        }
        resolve(
            credential,
            |key| env::var(key).ok(),
            cfg!(target_os = "macos"),
            |mut command| command.output(),
        )
        .await
    }

    pub(crate) async fn optional_token(&self, credential: Credential) -> Option<Redacted> {
        self.fetch(credential).await.ok().flatten()
    }
}

#[cfg(test)]
pub(crate) fn fixed_secrets(entries: &[(&'static str, &'static str)]) -> SecretSource {
    let values: HashMap<_, _> = entries.iter().copied().collect();
    Box::new(move |credential| {
        let key = credential.env_secret(|name| values.get(name).copied());
        Box::pin(ready(Ok(key)))
    })
}

async fn resolve<Fut: Future<Output = io::Result<Output>>>(
    credential: Credential,
    env_reader: impl Fn(&str) -> Option<String>,
    keychain_supported: bool,
    run: impl FnOnce(Command) -> Fut,
) -> Result<Option<Redacted>, SecretLookupError> {
    if let Some(secret) = credential.env_secret(&env_reader) {
        return Ok(Some(secret));
    }

    let name = credential.env_names()[0];
    let (program, args): (_, &[&str]) = match credential {
        Credential::GitHub => ("gh", &["auth", "token"]),
        _ if !keychain_supported
            || env_reader(NO_KEYCHAIN_VAR).is_some_and(|v| v.trim() == "1") =>
        {
            return Ok(None);
        }
        _ => (SECURITY_BIN, &["find-generic-password", "-s", name, "-w"]),
    };
    let mut command = Command::new(program);
    command.args(args).kill_on_drop(true);
    let reason = match timeout(LOOKUP_TIMEOUT, run(command)).await {
        Ok(Ok(output)) if output.status.success() => match credential {
            Credential::Brave | Credential::Parallel => {
                if let Some(key) = String::from_utf8(output.stdout)
                    .ok()
                    .and_then(Redacted::new)
                {
                    return Ok(Some(key));
                }
                "Keychain returned an empty or invalid key".into()
            }
            Credential::GitHub => {
                if let Ok(token) = String::from_utf8(output.stdout) {
                    return Ok(Redacted::new(token));
                }
                warn!(target: GITHUB_CREDENTIAL_LOG_TARGET, "gh auth token printed invalid UTF-8; falling back to unauthenticated");
                "credential command printed invalid UTF-8".into()
            }
        },
        Ok(Ok(output)) => {
            let code = output.status.code().unwrap_or(-1);
            if credential == Credential::GitHub {
                warn!(target: GITHUB_CREDENTIAL_LOG_TARGET, redacted_reason = %format!("non-zero exit (code {code}); stderr withheld"),
                    "gh auth token failed; falling back to unauthenticated");
            } else if code == SECURITY_ITEM_NOT_FOUND_EXIT {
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
            if credential == Credential::GitHub {
                warn!(target: GITHUB_CREDENTIAL_LOG_TARGET, error = %e, "gh auth token command failed; falling back to unauthenticated");
            } else {
                warn!(secret = name, error = %e, "keychain lookup could not start");
            }
            "credential command could not start".into()
        }
        Err(_) => {
            let seconds = LOOKUP_TIMEOUT.as_secs();
            if credential == Credential::GitHub {
                warn!(target: GITHUB_CREDENTIAL_LOG_TARGET, "gh auth token timed out after {seconds}s; falling back to unauthenticated");
            } else {
                warn!(secret = name, "keychain lookup timed out after {seconds}s");
            }
            format!("credential command timed out after {seconds}s")
        }
    };

    Err(SecretLookupError::new(credential, reason))
}

#[cfg(test)]
mod tests;
