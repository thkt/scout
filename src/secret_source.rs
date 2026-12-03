#[cfg(test)]
use std::collections::HashMap;
use std::env;
use std::future::Future;
use std::io;
#[cfg(test)]
use std::pin::Pin;
use std::process::Output;
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;
use tracing::{debug, warn};

use crate::brave::client::API_KEY_VAR;
use crate::redacted::Redacted;
use crate::slack::TOKEN_VAR;

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const SECURITY_BIN: &str = "/usr/bin/security";
const NO_KEYCHAIN_VAR: &str = "SCOUT_NO_KEYCHAIN";
const SECURITY_ITEM_NOT_FOUND_EXIT: i32 = 44;
const GITHUB_CREDENTIAL_LOG_TARGET: &str = "scout::token_source";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credential {
    Brave,
    Parallel,
    Slack,
    GitHub,
}

impl Credential {
    fn env_names(self) -> &'static [&'static str] {
        match self {
            Self::Parallel => &["PARALLEL_API_KEY"],
            Self::Brave => &[API_KEY_VAR],
            Self::Slack => &[TOKEN_VAR],
            Self::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{credential:?} credential lookup failed for {name}: {reason}", name = .credential.env_names()[0])]
pub(crate) struct SecretLookupError {
    credential: Credential,
    reason: String,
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
pub(crate) type SecretFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<Redacted>, SecretLookupError>> + Send + 'a>>;

#[cfg(test)]
pub(crate) trait SecretSource: Send + Sync {
    fn fetch(&self, credential: Credential) -> SecretFuture<'_>;
}

#[derive(Default)]
pub(crate) struct Secrets {
    #[cfg(test)]
    pub(crate) source: Option<Arc<dyn SecretSource>>,
}

impl Secrets {
    pub(crate) async fn fetch(
        &self,
        credential: Credential,
    ) -> Result<Option<Redacted>, SecretLookupError> {
        #[cfg(test)]
        if let Some(source) = &self.source {
            return source.fetch(credential).await;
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
#[derive(Default)]
pub(crate) struct StaticSecretSource(pub HashMap<&'static str, &'static str>);

#[cfg(test)]
impl SecretSource for StaticSecretSource {
    fn fetch(&self, credential: Credential) -> SecretFuture<'_> {
        Box::pin(async move {
            Ok(credential
                .env_names()
                .iter()
                .find_map(|name| Redacted::new(*self.0.get(name)?)))
        })
    }
}

async fn resolve<Fut: Future<Output = io::Result<Output>>>(
    credential: Credential,
    env_reader: impl Fn(&str) -> Option<String>,
    keychain_supported: bool,
    run: impl FnOnce(Command) -> Fut,
) -> Result<Option<Redacted>, SecretLookupError> {
    let names = credential.env_names();
    if let Some(secret) = names
        .iter()
        .find_map(|name| env_reader(name).and_then(Redacted::new))
    {
        return Ok(Some(secret));
    }

    let name = names[0];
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
            Credential::GitHub | Credential::Slack => {
                return Ok(Redacted::new(String::from_utf8_lossy_owned(output.stdout)));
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
