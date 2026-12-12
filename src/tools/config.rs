use std::ops::RangeInclusive;
use std::time::Duration;
use std::{env, fmt, str::FromStr};

use tracing::info;

use crate::retry::RetryPolicy;

use super::errors::ScoutError;

const TIMEOUT_SECS: RangeInclusive<u64> = 1..=600;
const FETCH_TIMEOUT: &str = "SCOUT_FETCH_TIMEOUT_SECS";
const SEARCH_TIMEOUT: &str = "SCOUT_SEARCH_TIMEOUT_SECS";
const RESEARCH_TIMEOUT: &str = "SCOUT_RESEARCH_TIMEOUT_SECS";
const GITHUB_TIMEOUT: &str = "SCOUT_GITHUB_TIMEOUT_SECS";
const MAX_RETRIES: &str = "SCOUT_MAX_RETRIES";
const RETRIES: RangeInclusive<u32> = 0..=10;

#[derive(Debug, Clone, Copy)]
pub(super) struct RuntimeConfig {
    pub(super) fetch_timeout: Duration,
    pub(super) search_timeout: Duration,
    pub(super) research_timeout: Duration,
    pub(super) github_timeout: Duration,
    pub(super) retry: RetryPolicy,
}

pub(super) fn invalid_settings() -> Vec<(&'static str, String)> {
    let mut issues = Vec::new();
    for key in [
        FETCH_TIMEOUT,
        SEARCH_TIMEOUT,
        RESEARCH_TIMEOUT,
        GITHUB_TIMEOUT,
    ] {
        if read_number(&|k| env::var(k), key, 1, TIMEOUT_SECS).is_err() {
            issues.push((
                key,
                format!("{}..={} seconds", TIMEOUT_SECS.start(), TIMEOUT_SECS.end()),
            ));
        }
    }
    if read_number(&|k| env::var(k), MAX_RETRIES, 0, RETRIES).is_err() {
        issues.push((
            MAX_RETRIES,
            format!("{}..={}", RETRIES.start(), RETRIES.end()),
        ));
    }
    issues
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
        macro_rules! config {
            ($($member:ident, $seconds:ident, $name:ident, $default:literal);+ $(;)?) => {{
                $(let $seconds = read_number(&get_var, $name, $default, TIMEOUT_SECS)?;)+
                let max_retries = read_number(
                    &get_var, MAX_RETRIES, RetryPolicy::DEFAULT.max_retries, RETRIES,
                )?;
                $(if $seconds != $default {
                    info!($seconds, "{} override applied", $name);
                })+
                if max_retries != RetryPolicy::DEFAULT.max_retries {
                    info!(max_retries, "{MAX_RETRIES} override applied");
                }
                Ok(Self {
                    $($member: Duration::from_secs($seconds),)+
                    retry: RetryPolicy::new(max_retries),
                })
            }};
        }
        config! {
            fetch_timeout, fetch_timeout_secs, FETCH_TIMEOUT, 95;
            search_timeout, search_timeout_secs, SEARCH_TIMEOUT, 45;
            research_timeout, research_timeout_secs, RESEARCH_TIMEOUT, 45;
            github_timeout, github_timeout_secs, GITHUB_TIMEOUT, 180;
        }
    }
}

fn read_number<T: FromStr + PartialOrd + fmt::Display>(
    get_var: &impl Fn(&str) -> Result<String, env::VarError>,
    key: &str,
    default: T,
    bounds: RangeInclusive<T>,
) -> Result<T, ScoutError> {
    let interval = format_args!("{} and {}", bounds.start(), bounds.end());
    let (range, required) = if key == MAX_RETRIES {
        (interval, format_args!("at most {}", bounds.end()))
    } else {
        (
            format_args!("{interval} seconds"),
            format_args!("between {interval} seconds"),
        )
    };
    let value = match get_var(key) {
        Ok(raw) => raw.trim().parse().map_err(|_| {
            ScoutError::user_error(format!(
                "{key} must be an integer between {range}, got: {raw:?}"
            ))
        })?,
        Err(env::VarError::NotPresent) => default,
        Err(env::VarError::NotUnicode(_)) => {
            return Err(ScoutError::user_error(format!("{key} must be valid UTF-8")));
        }
    };
    if bounds.contains(&value) {
        return Ok(value);
    }
    Err(ScoutError::user_error(format!(
        "{key} must be {required}, got: {value}"
    )))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::env::VarError;
    use std::ffi::OsString;

    use crate::envelope::ErrorCode;

    use super::*;

    const OVERRIDES: [(&str, &str); 5] = [
        ("SCOUT_FETCH_TIMEOUT_SECS", "120"),
        ("SCOUT_SEARCH_TIMEOUT_SECS", "102"),
        ("SCOUT_RESEARCH_TIMEOUT_SECS", "103"),
        ("SCOUT_GITHUB_TIMEOUT_SECS", "200"),
        ("SCOUT_MAX_RETRIES", "3"),
    ];
    const DEFAULTS: [u64; 5] = [95, 45, 45, 180, 2];

    fn load(settings: &[(&str, &str)]) -> Result<RuntimeConfig, ScoutError> {
        RuntimeConfig::from_env_with(|key| {
            settings
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, raw)| (*raw).to_owned())
                .ok_or(VarError::NotPresent)
        })
    }

    fn assert_settings(cfg: RuntimeConfig, expected: [u64; 5]) {
        let [fetch, search, research, github, retries] = expected;
        assert_eq!(
            [
                cfg.fetch_timeout,
                cfg.search_timeout,
                cfg.research_timeout,
                cfg.github_timeout
            ],
            [fetch, search, research, github].map(Duration::from_secs)
        );
        assert_eq!(u64::from(cfg.retry.max_retries), retries);
    }

    #[test]
    fn tuning_respects_integer_width_bounds_and_original_spelling() {
        assert_settings(load(&[]).unwrap(), DEFAULTS);
        for (i, (key, _)) in OVERRIDES.into_iter().enumerate() {
            let (width_max, valid, range, required) = if key == "SCOUT_MAX_RETRIES" {
                (u128::from(u32::MAX), 0..=10, "0 and 10", "at most 10")
            } else {
                (
                    u128::from(u64::MAX),
                    1..=600,
                    "1 and 600 seconds",
                    "between 1 and 600 seconds",
                )
            };
            let unusual = [
                "",
                "abc",
                "-5",
                " 00011 ",
                "4294967296",
                " 004294967296 ",
                "18446744073709551616",
            ];
            let decimals = (0..=601).map(|n| n.to_string());
            for raw in decimals.chain(unusual.map(str::to_owned)) {
                let result = load(&[(key, &raw)]);
                let message = match raw.trim().parse::<u128>() {
                    Ok(n) if valid.contains(&n) => {
                        let mut expected = DEFAULTS;
                        expected[i] = u64::try_from(n).unwrap();
                        assert_settings(result.unwrap(), expected);
                        continue;
                    }
                    Ok(n) if n <= width_max => format!("{key} must be {required}, got: {n}"),
                    _ => format!("{key} must be an integer between {range}, got: {raw:?}"),
                };
                let err = result.unwrap_err();
                err.assert_kind(ErrorCode::UsageError);
                assert_eq!(err.message(), message);
            }
        }
    }

    #[test]
    fn non_unicode_tuning_names_the_setting() {
        for (key, _) in OVERRIDES {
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
