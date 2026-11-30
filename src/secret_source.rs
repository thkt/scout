//! Resolve a credential when its client is first needed (DR-0018, DR-0039).

use std::env;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::process::Output;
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
/// Preserve the target used to filter GitHub credential diagnostics.
const GH_LOG: &str = "scout::token_source";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credential {
    Brave,
    Slack,
    GitHub,
}

pub(crate) type SecretFuture<'a> = Pin<Box<dyn Future<Output = Option<Redacted>> + Send + 'a>>;

pub(crate) trait SecretSource: Send + Sync {
    fn fetch(&self, credential: Credential) -> SecretFuture<'_>;
}

pub(crate) struct SystemSecrets;

impl SecretSource for SystemSecrets {
    fn fetch(&self, credential: Credential) -> SecretFuture<'_> {
        Box::pin(resolve(
            credential,
            |key| env::var(key).ok(),
            cfg!(target_os = "macos"),
            |mut command| command.output(),
        ))
    }
}

#[cfg(test)]
pub(crate) struct StaticSecretSource(pub Option<Redacted>);

#[cfg(test)]
impl SecretSource for StaticSecretSource {
    fn fetch(&self, _: Credential) -> SecretFuture<'_> {
        Box::pin(async { self.0.clone() })
    }
}

async fn resolve<Fut: Future<Output = io::Result<Output>>>(
    credential: Credential,
    env_reader: impl Fn(&str) -> Option<String>,
    keychain_supported: bool,
    run: impl FnOnce(Command) -> Fut,
) -> Option<Redacted> {
    let names: &[&str] = match credential {
        Credential::Brave => &[API_KEY_VAR],
        Credential::Slack => &[TOKEN_VAR],
        Credential::GitHub => &["GITHUB_TOKEN", "GH_TOKEN"],
    };
    for name in names {
        if let Some(secret) = env_reader(name).and_then(|value| Redacted::new(&value)) {
            return Some(secret);
        }
    }

    let name = names[0];
    let (program, args): (_, &[&str]) = match credential {
        Credential::GitHub => ("gh", &["auth", "token"]),
        _ if !keychain_supported
            || env_reader(NO_KEYCHAIN_VAR).is_some_and(|v| v.trim() == "1") =>
        {
            return None;
        }
        _ => (SECURITY_BIN, &["find-generic-password", "-s", name, "-w"]),
    };
    let mut command = Command::new(program);
    command.args(args).kill_on_drop(true);
    let output = match timeout(LOOKUP_TIMEOUT, run(command)).await {
        Ok(Ok(output)) => output,
        Ok(Err(e)) => {
            if credential == Credential::GitHub {
                warn!(target: GH_LOG, error = %e, "gh auth token command failed; falling back to unauthenticated");
            } else {
                warn!(secret = name, error = %e, "keychain lookup could not start");
            }
            return None;
        }
        Err(_) => {
            let seconds = LOOKUP_TIMEOUT.as_secs();
            if credential == Credential::GitHub {
                warn!(target: GH_LOG, "gh auth token timed out after {seconds}s; falling back to unauthenticated");
            } else {
                warn!(secret = name, "keychain lookup timed out after {seconds}s");
            }
            return None;
        }
    };

    if output.status.success() {
        return Redacted::new(&String::from_utf8_lossy(&output.stdout));
    }
    // Both helpers can echo secrets on stderr; log only the exit status.
    let code = output.status.code().unwrap_or(-1);
    if credential == Credential::GitHub {
        warn!(target: GH_LOG, redacted_reason = %format!("non-zero exit (code {code}); stderr withheld"),
            "gh auth token failed; falling back to unauthenticated");
    } else if code == 44 {
        debug!(secret = name, code, "no keychain item; stderr withheld");
    } else {
        warn!(
            secret = name,
            code, "keychain lookup failed; stderr withheld"
        );
    }
    None
}

#[cfg(test)]
mod tests;
