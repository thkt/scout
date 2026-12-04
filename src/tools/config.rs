use std::time::Duration;
use std::{env, fmt, str::FromStr};

use tracing::info;

use crate::clock::Clock;
use crate::retry::{DEFAULT_MAX_RETRIES, RetryPolicy};

use super::errors::ScoutError;

const FETCH_TIMEOUT: (&str, u64) = ("SCOUT_FETCH_TIMEOUT_SECS", 95);
const SEARCH_TIMEOUT: (&str, u64) = ("SCOUT_SEARCH_TIMEOUT_SECS", 45);
const RESEARCH_TIMEOUT: (&str, u64) = ("SCOUT_RESEARCH_TIMEOUT_SECS", 45);
const SLACK_TIMEOUT: (&str, u64) = ("SCOUT_SLACK_TIMEOUT_SECS", 60);
const GITHUB_TIMEOUT: (&str, u64) = ("SCOUT_GITHUB_TIMEOUT_SECS", 180);
const MAX_RETRIES: (&str, u32) = ("SCOUT_MAX_RETRIES", DEFAULT_MAX_RETRIES);

const TIMEOUT_MIN_SECS: u64 = 1;
const TIMEOUT_MAX_SECS: u64 = 600;
const RETRIES_CAP: u32 = 10;

#[derive(Debug, Clone, Copy)]
pub(super) struct RuntimeConfig {
    pub(super) fetch_timeout: Duration,
    pub(super) search_timeout: Duration,
    pub(super) research_timeout: Duration,
    pub(super) slack_timeout: Duration,
    pub(super) github_timeout: Duration,
    pub(super) retry: RetryPolicy,
}

impl RuntimeConfig {
    pub(super) fn from_env() -> Result<Self, ScoutError> {
        Self::from_env_with(|k| env::var(k))
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        Self::from_env_with(|_| Err(env::VarError::NotPresent)).expect("defaults are in range")
    }

    fn from_env_with(
        get_var: impl Fn(&str) -> Result<String, env::VarError>,
    ) -> Result<Self, ScoutError> {
        let timeout = |setting: (&str, u64)| {
            let range = format_args!("{TIMEOUT_MIN_SECS} and {TIMEOUT_MAX_SECS} seconds");
            let secs = read_number(&get_var, setting, range)?;
            if !(TIMEOUT_MIN_SECS..=TIMEOUT_MAX_SECS).contains(&secs) {
                return Err(ScoutError::user_error(format!(
                    "{} must be between {range}, got: {secs}",
                    setting.0
                )));
            }
            Ok(Duration::from_secs(secs))
        };
        let config = Self {
            fetch_timeout: timeout(FETCH_TIMEOUT)?,
            search_timeout: timeout(SEARCH_TIMEOUT)?,
            research_timeout: timeout(RESEARCH_TIMEOUT)?,
            slack_timeout: timeout(SLACK_TIMEOUT)?,
            github_timeout: timeout(GITHUB_TIMEOUT)?,
            retry: {
                let n = read_number(&get_var, MAX_RETRIES, format_args!("0 and {RETRIES_CAP}"))?;
                if n > RETRIES_CAP {
                    return Err(ScoutError::user_error(format!(
                        "{} must be at most {RETRIES_CAP}, got: {n}",
                        MAX_RETRIES.0
                    )));
                }
                RetryPolicy::new(n, Clock::System)
            },
        };
        config.surface_overrides();
        Ok(config)
    }

    fn surface_overrides(&self) {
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
        if self.retry.max_retries != DEFAULT_MAX_RETRIES {
            info!(
                max_retries = self.retry.max_retries,
                "{} override applied", MAX_RETRIES.0
            );
        }
    }
}

fn read_number<T: FromStr>(
    get_var: &impl Fn(&str) -> Result<String, env::VarError>,
    (key, default): (&str, T),
    range: fmt::Arguments<'_>,
) -> Result<T, ScoutError> {
    match get_var(key) {
        Ok(raw) => raw.trim().parse().map_err(|_| {
            ScoutError::user_error(format!(
                "{key} must be an integer between {range}, got: {raw:?}"
            ))
        }),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(env::VarError::NotUnicode(_)) => {
            Err(ScoutError::user_error(format!("{key} must be valid UTF-8")))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::env::VarError;
    use std::ffi::OsString;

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

    #[test]
    fn each_override_changes_only_its_own_setting() {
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
            assert_eq!(cfg.retry.max_retries, retries, "{key}");
        };
        assert_settings(
            RuntimeConfig::from_env_with(empty_env).unwrap(),
            defaults,
            2,
            "no overrides",
        );
        for (index, key) in [
            "SCOUT_FETCH_TIMEOUT_SECS",
            "SCOUT_SEARCH_TIMEOUT_SECS",
            "SCOUT_RESEARCH_TIMEOUT_SECS",
            "SCOUT_SLACK_TIMEOUT_SECS",
            "SCOUT_GITHUB_TIMEOUT_SECS",
        ]
        .into_iter()
        .enumerate()
        {
            for raw in ["1", "10", "30", "120", "200", "600"] {
                let mut budgets = defaults;
                budgets[index] = raw.parse().unwrap();
                let cfg = RuntimeConfig::from_env_with(single_env(key, raw)).unwrap();
                assert_settings(cfg, budgets, 2, key);
            }
        }
        for raw in ["0", "5", "10"] {
            let key = "SCOUT_MAX_RETRIES";
            let cfg = RuntimeConfig::from_env_with(single_env(key, raw)).unwrap();
            assert_settings(cfg, defaults, raw.parse().unwrap(), key);
        }
    }

    #[test]
    fn invalid_tuning_reports_usage_error() {
        for (key, value, reason) in [
            ("SCOUT_FETCH_TIMEOUT_SECS", "abc", "an integer"),
            ("SCOUT_MAX_RETRIES", "", "an integer"),
            ("SCOUT_FETCH_TIMEOUT_SECS", "0", "between"),
            ("SCOUT_RESEARCH_TIMEOUT_SECS", "601", "between"),
            ("SCOUT_MAX_RETRIES", "11", "at most"),
            ("SCOUT_MAX_RETRIES", "4294967296", "an integer"),
            ("SCOUT_SLACK_TIMEOUT_SECS", "-5", "an integer"),
            ("SCOUT_GITHUB_TIMEOUT_SECS", "0", "between"),
        ] {
            let err = RuntimeConfig::from_env_with(single_env(key, value)).unwrap_err();
            assert_eq!(err.error_kind(), ErrorCode::UsageError, "{key}={value}");
            assert_eq!(err.exit_code(), 64, "{key}={value}");
            assert!(err.message().contains(key), "{}", err.message());
            assert!(err.message().contains(reason), "{}", err.message());
        }
    }

    #[test]
    fn integer_width_and_raw_spelling_determine_the_diagnostic() {
        for (key, raw, expected) in [
            (
                FETCH_TIMEOUT.0,
                " 004294967296 ",
                "SCOUT_FETCH_TIMEOUT_SECS must be between 1 and 600 seconds, got: 4294967296",
            ),
            (
                MAX_RETRIES.0,
                " 004294967296 ",
                "SCOUT_MAX_RETRIES must be an integer between 0 and 10, got: \" 004294967296 \"",
            ),
            (
                MAX_RETRIES.0,
                " 00011 ",
                "SCOUT_MAX_RETRIES must be at most 10, got: 11",
            ),
        ] {
            let error = RuntimeConfig::from_env_with(single_env(key, raw)).unwrap_err();
            assert_eq!(error.message(), expected);
        }
    }

    #[test]
    fn non_utf8_tuning_value_is_a_usage_error_rather_than_the_default() {
        let err = RuntimeConfig::from_env_with(|key| match key {
            "SCOUT_MAX_RETRIES" => Err(VarError::NotUnicode(OsString::new())),
            _ => Err(VarError::NotPresent),
        })
        .unwrap_err();
        assert_eq!(err.error_kind(), ErrorCode::UsageError);
        assert_eq!(err.message(), "SCOUT_MAX_RETRIES must be valid UTF-8");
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

    #[test]
    fn default_budgets_cover_inner_requests() {
        use crate::brave::client::REQUEST_TIMEOUT;
        #[cfg(feature = "js-rendering")]
        use crate::fetch::CDP_TIMEOUT;
        use crate::search::engine::FETCH_TIMEOUT;
        use crate::tools::builder::HTTP_TIMEOUT;
        use crate::tools::repo::CANDIDATE_FETCH_TIMEOUT;

        let cfg = RuntimeConfig::for_test();
        assert!(cfg.search_timeout > REQUEST_TIMEOUT * 2);
        assert!(cfg.research_timeout > REQUEST_TIMEOUT + FETCH_TIMEOUT);
        assert!(cfg.github_timeout > HTTP_TIMEOUT);
        assert!(cfg.github_timeout > CANDIDATE_FETCH_TIMEOUT);
        #[cfg(feature = "js-rendering")]
        assert!(cfg.fetch_timeout > CDP_TIMEOUT);
    }

    #[tracing_test::traced_test]
    #[test]
    fn override_logs_match_the_configured_fields_in_order() {
        RuntimeConfig::from_env_with(single_env(MAX_RETRIES.0, " 02 ")).unwrap();
        assert!(!logs_contain("override applied"));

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
