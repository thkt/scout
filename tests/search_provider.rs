mod common;

use common::{parse_envelope, scout_with_clean_env};

#[test]
fn absent_search_credentials_identify_both_available_choices() {
    for command in ["search", "research"] {
        let output = scout_with_clean_env()
            .args(["--json", command, "documentation"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(64), "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        let envelope = parse_envelope(&output, command);
        assert_eq!(envelope["error"]["code"], "USAGE_ERROR");
        let message = envelope["error"].to_string();
        for key in ["PARALLEL_API_KEY", "BRAVE_SEARCH_API_KEY"] {
            assert!(message.contains(key), "{command}: {message}");
        }
    }
}

#[test]
fn explicit_provider_requires_its_own_key_even_when_the_other_key_exists() {
    for command in ["search", "research"] {
        for (provider, required, other) in [
            ("parallel", "PARALLEL_API_KEY", "BRAVE_SEARCH_API_KEY"),
            ("brave", "BRAVE_SEARCH_API_KEY", "PARALLEL_API_KEY"),
        ] {
            for other_key_present in [false, true] {
                let mut cmd = scout_with_clean_env();
                cmd.env("HTTPS_PROXY", "http://127.0.0.1:9")
                    .env("HTTP_PROXY", "http://127.0.0.1:9")
                    .env("SCOUT_MAX_RETRIES", "0")
                    .env("SCOUT_SEARCH_TIMEOUT_SECS", "1")
                    .env("SCOUT_RESEARCH_TIMEOUT_SECS", "1");
                if other_key_present {
                    cmd.env(other, "unused-test-key");
                }
                let output = cmd
                    .args(["--json", command, "documentation", "--provider", provider])
                    .output()
                    .unwrap();
                assert_eq!(output.status.code(), Some(64), "{command} {provider}");
                assert!(output.stdout.is_empty());
                let envelope = parse_envelope(&output, command);
                assert_eq!(envelope["error"]["code"], "USAGE_ERROR");
                let message = envelope["error"].to_string();
                assert!(
                    message.contains(required),
                    "{command} {provider}: {message}"
                );
                assert!(
                    !message.contains("unexpected argument"),
                    "the provider must parse before checking its credential: {message}"
                );
            }
        }
    }
}

#[test]
fn search_and_research_help_document_provider_keys_and_manual_retry() {
    for command in ["search", "research"] {
        let output = scout_with_clean_env()
            .args([command, "--help"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let help = String::from_utf8(output.stdout).unwrap();
        for required in [
            "--provider",
            "parallel",
            "brave",
            "PARALLEL_API_KEY",
            "BRAVE_SEARCH_API_KEY",
            "--provider brave",
        ] {
            assert!(
                help.contains(required),
                "{command} help missing {required}: {help}"
            );
        }
    }
}
