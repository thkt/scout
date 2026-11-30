use std::env;
use std::time::Duration;

use tracing::info;

use crate::retry::DEFAULT_MAX_RETRIES;

use super::errors::ScoutError;

const FETCH_TIMEOUT: (&str, u64) = ("SCOUT_FETCH_TIMEOUT_SECS", 95);
const SEARCH_TIMEOUT: (&str, u64) = ("SCOUT_SEARCH_TIMEOUT_SECS", 45);
const RESEARCH_TIMEOUT: (&str, u64) = ("SCOUT_RESEARCH_TIMEOUT_SECS", 45);
const SLACK_TIMEOUT: (&str, u64) = ("SCOUT_SLACK_TIMEOUT_SECS", 60);
/// Outer command budget; a slow GitHub request may exhaust it before the final retry.
const GITHUB_TIMEOUT: (&str, u64) = ("SCOUT_GITHUB_TIMEOUT_SECS", 180);
const ENV_MAX_RETRIES: &str = "SCOUT_MAX_RETRIES";

const TIMEOUT_MIN_SECS: u64 = 1;
const TIMEOUT_MAX_SECS: u64 = 600;
/// Upper bound on the retry count, so a misconfigured agent cannot starve scout
/// by chaining requests.
///
/// The cap does not bound wall-clock on its own: `jittered_backoff` doubles from
/// `INITIAL_BACKOFF_MS` and each sleep is capped at `MAX_RETRY_AFTER_SECS` (300),
/// so ten retries can sleep for roughly 800s in total. What cuts a run short is
/// the surrounding per-command budget — `fetch_timeout`, `search_timeout`,
/// `research_timeout`, `slack_timeout`, `github_timeout` — each overridable via its `SCOUT_*_SECS`
/// variable and itself capped at `TIMEOUT_MAX_SECS`.
const RETRIES_CAP: u32 = 10;

/// Runtime tuning loaded from `SCOUT_*` env vars. Each field has a
/// hard-coded default and validates against a min/max range so a
/// misconfigured agent fails fast instead of running with an extreme value.
#[derive(Debug, Clone, Copy)]
pub(super) struct RuntimeConfig {
    pub(super) fetch_timeout: Duration,
    pub(super) search_timeout: Duration,
    pub(super) research_timeout: Duration,
    pub(super) slack_timeout: Duration,
    pub(super) github_timeout: Duration,
    pub(super) max_retries: u32,
}

impl RuntimeConfig {
    pub(super) fn from_env() -> Result<Self, ScoutError> {
        Self::from_env_with(|k| env::var(k))
    }

    /// The built-in defaults, as `from_env` yields with no `SCOUT_*` variable set.
    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        Self::from_env_with(|_| Err(env::VarError::NotPresent)).expect("defaults are in range")
    }

    /// Wraps [`Self::from_env`] with a caller-supplied env reader so tests
    /// can exercise parse and range failures without
    /// `unsafe { std::env::set_var(...) }` (forbidden by `unsafe_code = "forbid"`).
    fn from_env_with<F>(get_var: F) -> Result<Self, ScoutError>
    where
        F: Fn(&str) -> Result<String, env::VarError>,
    {
        let timeout = |setting| parse_timeout(&get_var, setting);
        let config = Self {
            fetch_timeout: timeout(FETCH_TIMEOUT)?,
            search_timeout: timeout(SEARCH_TIMEOUT)?,
            research_timeout: timeout(RESEARCH_TIMEOUT)?,
            slack_timeout: timeout(SLACK_TIMEOUT)?,
            github_timeout: timeout(GITHUB_TIMEOUT)?,
            max_retries: parse_max_retries(&get_var)?,
        };
        config.surface_overrides();
        Ok(config)
    }

    /// Emit one `info!` per `SCOUT_*` field whose value differs from the
    /// hard-coded default. Lets an operator inspect "which tuning is active"
    /// at the default log level without scanning the env for `SCOUT_*`.
    /// Silent when every field is on its default (no-op events are noise).
    fn surface_overrides(&self) {
        // Each tracing field keeps its static name so log consumers can select it.
        macro_rules! log_timeout {
            ($setting:ident, $value:ident, $field:ident) => {{
                let (name, default) = $setting;
                let seconds = self.$value.as_secs();
                if seconds != default {
                    info!($field = seconds, "{name} override applied");
                }
            }};
        }
        log_timeout!(FETCH_TIMEOUT, fetch_timeout, fetch_timeout_secs);
        log_timeout!(SEARCH_TIMEOUT, search_timeout, search_timeout_secs);
        log_timeout!(RESEARCH_TIMEOUT, research_timeout, research_timeout_secs);
        log_timeout!(SLACK_TIMEOUT, slack_timeout, slack_timeout_secs);
        log_timeout!(GITHUB_TIMEOUT, github_timeout, github_timeout_secs);
        if self.max_retries != DEFAULT_MAX_RETRIES {
            info!(
                max_retries = self.max_retries,
                "{ENV_MAX_RETRIES} override applied"
            );
        }
    }
}

/// Read an env var with the "unset means default, anything else must parse"
/// contract. `VarError::NotUnicode` is treated as a configured-but-invalid
/// value (UsageError), not as "absent" — the agent shouldn't accidentally
/// fall through to the default when the value was set but unreadable.
fn read_env_raw<F>(get_var: &F, key: &str) -> Result<Option<String>, ScoutError>
where
    F: Fn(&str) -> Result<String, env::VarError>,
{
    match get_var(key) {
        Ok(v) => Ok(Some(v)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => {
            Err(ScoutError::user_error(format!("{key} must be valid UTF-8")))
        }
    }
}

fn parse_timeout<F>(get_var: &F, (key, default): (&str, u64)) -> Result<Duration, ScoutError>
where
    F: Fn(&str) -> Result<String, env::VarError>,
{
    let Some(raw) = read_env_raw(get_var, key)? else {
        return Ok(Duration::from_secs(default));
    };
    let secs: u64 = raw.trim().parse().map_err(|_| {
        ScoutError::user_error(format!(
            "{key} must be an integer between {TIMEOUT_MIN_SECS} and {TIMEOUT_MAX_SECS} seconds, got: {raw:?}"
        ))
    })?;
    if !(TIMEOUT_MIN_SECS..=TIMEOUT_MAX_SECS).contains(&secs) {
        return Err(ScoutError::user_error(format!(
            "{key} must be between {TIMEOUT_MIN_SECS} and {TIMEOUT_MAX_SECS} seconds, got: {secs}"
        )));
    }
    Ok(Duration::from_secs(secs))
}

fn parse_max_retries<F>(get_var: &F) -> Result<u32, ScoutError>
where
    F: Fn(&str) -> Result<String, env::VarError>,
{
    let Some(raw) = read_env_raw(get_var, ENV_MAX_RETRIES)? else {
        return Ok(DEFAULT_MAX_RETRIES);
    };
    let n: u32 = raw.trim().parse().map_err(|_| {
        ScoutError::user_error(format!(
            "{ENV_MAX_RETRIES} must be an integer between 0 and {RETRIES_CAP}, got: {raw:?}"
        ))
    })?;
    if n > RETRIES_CAP {
        return Err(ScoutError::user_error(format!(
            "{ENV_MAX_RETRIES} must be at most {RETRIES_CAP}, got: {n}"
        )));
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use std::env::VarError;

    use crate::envelope::ErrorCode;

    use super::*;

    fn empty_env(_: &str) -> Result<String, VarError> {
        Err(VarError::NotPresent)
    }

    fn single_env(
        target: &'static str,
        value: &'static str,
    ) -> impl Fn(&str) -> Result<String, VarError> {
        move |k| {
            if k == target {
                Ok(value.to_owned())
            } else {
                Err(VarError::NotPresent)
            }
        }
    }

    /// [T-CFG001] Every override changes only its own field.
    #[test]
    fn defaults_and_individual_overrides() {
        let defaults = [95, 45, 45, 60, 180];
        let assert_settings = |cfg: RuntimeConfig, budgets: [u64; 5], retries, key| {
            let actual = [
                cfg.fetch_timeout,
                cfg.search_timeout,
                cfg.research_timeout,
                cfg.slack_timeout,
                cfg.github_timeout,
            ];
            assert_eq!(actual, budgets.map(Duration::from_secs), "{key}");
            assert_eq!(cfg.max_retries, retries, "{key}");
        };
        assert_settings(
            RuntimeConfig::from_env_with(empty_env).unwrap(),
            defaults,
            2,
            "no overrides",
        );
        for (key, raw, budgets, retries) in [
            // [T-CFG002]
            ("SCOUT_FETCH_TIMEOUT_SECS", "120", [120, 45, 45, 60, 180], 2),
            // [T-CFG027]
            (
                "SCOUT_SEARCH_TIMEOUT_SECS",
                "120",
                [95, 120, 45, 60, 180],
                2,
            ),
            // [T-CFG003]
            (
                "SCOUT_RESEARCH_TIMEOUT_SECS",
                "30",
                [95, 45, 30, 60, 180],
                2,
            ),
            // [T-CFG004]
            ("SCOUT_SLACK_TIMEOUT_SECS", "10", [95, 45, 45, 10, 180], 2),
            ("SCOUT_GITHUB_TIMEOUT_SECS", "200", [95, 45, 45, 60, 200], 2),
            // [T-CFG005]
            ("SCOUT_MAX_RETRIES", "5", defaults, 5),
            // [T-CFG006]
            ("SCOUT_MAX_RETRIES", "0", defaults, 0),
        ] {
            let cfg = RuntimeConfig::from_env_with(single_env(key, raw)).unwrap();
            assert_settings(cfg, budgets, retries, key);
        }
    }

    /// Invalid values identify the setting and exit 64.
    #[test]
    fn invalid_tuning_reports_usage_error() {
        for (key, value, reason) in [
            // [T-CFG010]
            ("SCOUT_FETCH_TIMEOUT_SECS", "abc", "an integer"),
            // [T-CFG011]
            ("SCOUT_MAX_RETRIES", "", "an integer"),
            // [T-CFG012]
            ("SCOUT_FETCH_TIMEOUT_SECS", "0", "between"),
            // [T-CFG013]
            ("SCOUT_RESEARCH_TIMEOUT_SECS", "601", "between"),
            // [T-CFG014]
            ("SCOUT_MAX_RETRIES", "11", "at most"),
            // [T-CFG015]
            ("SCOUT_SLACK_TIMEOUT_SECS", "-5", "an integer"),
            // [T-CFG022]
            ("SCOUT_GITHUB_TIMEOUT_SECS", "0", "between"),
        ] {
            let err = RuntimeConfig::from_env_with(single_env(key, value)).unwrap_err();
            assert_eq!(err.error_kind(), ErrorCode::UsageError, "{key}={value}");
            assert_eq!(err.exit_code(), 64, "{key}={value}");
            assert!(err.message().contains(key), "{}", err.message());
            assert!(err.message().contains(reason), "{}", err.message());
        }
    }

    #[tracing_test::traced_test]
    #[test]
    fn invalid_config_reports_first_error_and_emits_no_override() {
        let err = RuntimeConfig::from_env_with(|key| match key {
            "SCOUT_FETCH_TIMEOUT_SECS" => Ok("120".into()),
            "SCOUT_RESEARCH_TIMEOUT_SECS" | "SCOUT_MAX_RETRIES" => Ok("invalid".into()),
            _ => Err(VarError::NotPresent),
        })
        .unwrap_err();
        assert!(err.message().contains("SCOUT_RESEARCH_TIMEOUT_SECS"));
        assert!(!logs_contain("override applied"));
    }

    /// Default command budgets
    /// cover the inner requests needed to make progress.
    #[test]
    fn default_budgets_cover_inner_requests() {
        use crate::brave::client::REQUEST_TIMEOUT;
        #[cfg(feature = "js-rendering")]
        use crate::fetch::CDP_TIMEOUT;
        use crate::search::engine::FETCH_TIMEOUT;
        use crate::tools::builder::HTTP_TIMEOUT;
        use crate::tools::repo::CANDIDATE_FETCH_TIMEOUT;

        let cfg = RuntimeConfig::for_test();
        // [T-CFG028]
        assert!(cfg.search_timeout > REQUEST_TIMEOUT * 2);
        // [T-CFG026]
        assert!(cfg.research_timeout > REQUEST_TIMEOUT + FETCH_TIMEOUT);
        // [T-CFG021]
        assert!(cfg.github_timeout > HTTP_TIMEOUT);
        assert!(cfg.github_timeout > CANDIDATE_FETCH_TIMEOUT);
        // [T-CFG025]
        #[cfg(feature = "js-rendering")]
        assert!(cfg.fetch_timeout > CDP_TIMEOUT);
    }

    /// [T-CFG-LOG001] [T-CFG-LOG002] [T-CFG-LOG003]
    /// Observe defaults, each override on its own, then all overrides together.
    #[tracing_test::traced_test]
    #[test]
    fn override_logs_match_the_configured_fields_in_order() {
        let settings = [
            ("SCOUT_FETCH_TIMEOUT_SECS", "120", "fetch_timeout_secs"),
            ("SCOUT_SEARCH_TIMEOUT_SECS", "102", "search_timeout_secs"),
            (
                "SCOUT_RESEARCH_TIMEOUT_SECS",
                "103",
                "research_timeout_secs",
            ),
            ("SCOUT_SLACK_TIMEOUT_SECS", "104", "slack_timeout_secs"),
            ("SCOUT_GITHUB_TIMEOUT_SECS", "200", "github_timeout_secs"),
            ("SCOUT_MAX_RETRIES", "3", "max_retries"),
        ];
        let mut seen = 0;
        for active in [&settings[..0]]
            .into_iter()
            .chain(settings.chunks(1))
            .chain([&settings[..]])
        {
            RuntimeConfig::from_env_with(|key| {
                active
                    .iter()
                    .find(|(name, _, _)| *name == key)
                    .map(|(_, raw, _)| (*raw).to_owned())
                    .ok_or(VarError::NotPresent)
            })
            .unwrap();
            logs_assert(|lines| {
                let events: Vec<_> = lines
                    .iter()
                    .filter(|line| line.contains("override applied"))
                    .collect();
                if events.len() != seen + active.len() {
                    return Err(format!("unexpected events for {active:?}: {events:?}"));
                }
                for (line, (name, value, field)) in events[seen..].iter().zip(active) {
                    let expected = format!("{field}={value}");
                    if !line.contains(&format!("{name} override applied"))
                        || !line.split_whitespace().any(|word| word == "INFO")
                        || !line.split_whitespace().any(|word| word == expected)
                    {
                        return Err(format!(
                            "expected an INFO event for {name} with {expected}: {line}"
                        ));
                    }
                }
                Ok(())
            });
            seen += active.len();
        }
    }
}
