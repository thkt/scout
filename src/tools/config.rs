use std::time::Duration;
use std::{env, fmt, str::FromStr};

use tracing::info;

use crate::clock::Clock;
use crate::retry::{DEFAULT_MAX_RETRIES, RetryPolicy};

use super::errors::ScoutError;

const TIMEOUT_MIN_SECS: u64 = 1;
const TIMEOUT_MAX_SECS: u64 = 600;
const MAX_RETRIES: &str = "SCOUT_MAX_RETRIES";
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
        let timeout = |name, default| {
            let range = format_args!("{TIMEOUT_MIN_SECS} and {TIMEOUT_MAX_SECS} seconds");
            let secs = read_number(&get_var, (name, default), range)?;
            if !(TIMEOUT_MIN_SECS..=TIMEOUT_MAX_SECS).contains(&secs) {
                return Err(ScoutError::user_error(format!(
                    "{name} must be between {range}, got: {secs}"
                )));
            }
            Ok(secs)
        };
        let retries = || {
            let n = read_number(
                &get_var,
                (MAX_RETRIES, DEFAULT_MAX_RETRIES),
                format_args!("0 and {RETRIES_CAP}"),
            )?;
            if n > RETRIES_CAP {
                return Err(ScoutError::user_error(format!(
                    "{MAX_RETRIES} must be at most {RETRIES_CAP}, got: {n}"
                )));
            }
            Ok(n)
        };
        // Static tracing field names and the corresponding config fields share this order.
        macro_rules! config {
            ($($member:ident, $seconds:ident, $name:literal, $default:literal);+ $(;)?) => {{
                $(let $seconds = timeout($name, $default)?;)+
                let max_retries = retries()?;
                // Logging starts only once all six reads have succeeded.
                $(if $seconds != $default {
                    info!($seconds, "{} override applied", $name);
                })+
                if max_retries != DEFAULT_MAX_RETRIES {
                    info!(max_retries, "{MAX_RETRIES} override applied");
                }
                Ok(Self {
                    $($member: Duration::from_secs($seconds),)+
                    retry: RetryPolicy::new(max_retries, Clock::System),
                })
            }};
        }
        config! {
            fetch_timeout, fetch_timeout_secs, "SCOUT_FETCH_TIMEOUT_SECS", 95;
            search_timeout, search_timeout_secs, "SCOUT_SEARCH_TIMEOUT_SECS", 45;
            research_timeout, research_timeout_secs, "SCOUT_RESEARCH_TIMEOUT_SECS", 45;
            slack_timeout, slack_timeout_secs, "SCOUT_SLACK_TIMEOUT_SECS", 60;
            github_timeout, github_timeout_secs, "SCOUT_GITHUB_TIMEOUT_SECS", 180;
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
    use std::cell::Cell;
    use std::env::VarError;
    use std::ffi::OsString;

    use crate::envelope::ErrorCode;

    use super::*;

    const OVERRIDES: [(&str, &str); 6] = [
        ("SCOUT_FETCH_TIMEOUT_SECS", "120"),
        ("SCOUT_SEARCH_TIMEOUT_SECS", "102"),
        ("SCOUT_RESEARCH_TIMEOUT_SECS", "103"),
        ("SCOUT_SLACK_TIMEOUT_SECS", "104"),
        ("SCOUT_GITHUB_TIMEOUT_SECS", "200"),
        ("SCOUT_MAX_RETRIES", "3"),
    ];
    const DEFAULTS: [u64; 6] = [95, 45, 45, 60, 180, 2];

    fn load(settings: &[(&str, &str)]) -> Result<RuntimeConfig, ScoutError> {
        RuntimeConfig::from_env_with(|key| {
            settings
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, raw)| (*raw).to_owned())
                .ok_or(VarError::NotPresent)
        })
    }

    fn assert_settings(cfg: RuntimeConfig, expected: [u64; 6]) {
        let timeouts = [
            cfg.fetch_timeout,
            cfg.search_timeout,
            cfg.research_timeout,
            cfg.slack_timeout,
            cfg.github_timeout,
        ];
        for (timeout, seconds) in timeouts.into_iter().zip(expected) {
            assert_eq!(timeout, Duration::from_secs(seconds));
        }
        assert_eq!(u64::from(cfg.retry.max_retries), expected[5]);
    }

    #[test]
    fn each_override_changes_only_its_own_setting() {
        assert_settings(load(&[]).unwrap(), DEFAULTS);
        for (i, (key, _)) in OVERRIDES.into_iter().enumerate() {
            let inputs: &[&str] = if key == "SCOUT_MAX_RETRIES" {
                &["0", "5", "10"]
            } else {
                &["1", "10", "30", "120", "200", "600"]
            };
            for &raw in inputs {
                let mut expected = DEFAULTS;
                expected[i] = raw.parse().unwrap();
                assert_settings(load(&[(key, raw)]).unwrap(), expected);
            }
        }
    }

    #[test]
    fn invalid_tuning_preserves_integer_width_raw_spelling_and_bounds() {
        for (key, _) in OVERRIDES {
            let check = |raw, suffix: String| {
                let err = load(&[(key, raw)]).unwrap_err();
                err.assert_kind(ErrorCode::UsageError);
                assert_eq!(err.message(), format!("{key} {suffix}"));
            };
            if key == "SCOUT_MAX_RETRIES" {
                for raw in ["", "4294967296", " 004294967296 "] {
                    check(
                        raw,
                        format!("must be an integer between 0 and 10, got: {raw:?}"),
                    );
                }
                for raw in ["11", " 00011 "] {
                    check(raw, "must be at most 10, got: 11".into());
                }
            } else {
                for raw in ["abc", "-5", "18446744073709551616"] {
                    check(
                        raw,
                        format!("must be an integer between 1 and 600 seconds, got: {raw:?}"),
                    );
                }
                for (raw, number) in [("0", "0"), ("601", "601"), (" 004294967296 ", "4294967296")]
                {
                    check(
                        raw,
                        format!("must be between 1 and 600 seconds, got: {number}"),
                    );
                }
            }
            let err = RuntimeConfig::from_env_with(|name| {
                if name == key {
                    Err(VarError::NotUnicode(OsString::new()))
                } else {
                    Err(VarError::NotPresent)
                }
            })
            .unwrap_err();
            err.assert_kind(ErrorCode::UsageError);
            assert_eq!(err.message(), format!("{key} must be valid UTF-8"));
        }
    }

    #[tracing_test::traced_test]
    #[test]
    fn invalid_config_reports_first_error_and_emits_no_override() {
        for mask in 1u32..1 << OVERRIDES.len() {
            let first = mask.trailing_zeros() as usize;
            let reads = Cell::new(0);
            let err = RuntimeConfig::from_env_with(|name| {
                let i = reads.get();
                let (expected, raw) = OVERRIDES[i];
                assert_eq!(name, expected);
                reads.set(i + 1);
                Ok(if mask & (1 << i) == 0 { raw } else { "invalid" }.to_owned())
            })
            .unwrap_err();
            assert_eq!(reads.get(), first + 1);
            assert!(
                err.message().starts_with(OVERRIDES[first].0),
                "{mask}: {err}"
            );
        }
        assert!(!logs_contain("override applied"));
    }

    #[test]
    fn default_budgets_cover_inner_requests() {
        #[cfg(feature = "js-rendering")]
        use crate::fetch::CDP_TIMEOUT;
        use crate::search::REQUEST_TIMEOUT;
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
        load(&[("SCOUT_MAX_RETRIES", " 02 ")]).unwrap();
        assert!(!logs_contain("override applied"));
        let mut seen = 0;
        for mask in 0..1 << OVERRIDES.len() {
            let active: Vec<_> = OVERRIDES
                .into_iter()
                .enumerate()
                .filter_map(|(i, setting)| (mask & (1 << i) != 0).then_some(setting))
                .collect();
            load(&active).unwrap();
            logs_assert(|lines| {
                let events: Vec<_> = lines
                    .iter()
                    .filter(|l| l.contains("override applied"))
                    .skip(seen)
                    .collect();
                if events.len() != active.len() {
                    return Err(format!("unexpected events for {active:?}: {events:?}"));
                }
                for (line, (name, raw)) in events.into_iter().zip(&active) {
                    let field = name.strip_prefix("SCOUT_").unwrap().to_ascii_lowercase();
                    if !line.ends_with(&format!("{name} override applied {field}={raw}"))
                        || !line.split_whitespace().any(|word| word == "INFO")
                    {
                        return Err(format!("unexpected event for {name}: {line}"));
                    }
                }
                Ok(())
            });
            seen += active.len();
        }
    }
}
