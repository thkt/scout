mod common;

use common::{assert_cli_failure, scout_with_clean_env};
use std::process::Command;

fn missing_credential(cmd: &mut Command, provider_args: &[&str]) -> String {
    let output = cmd
        .args(["--json", "search", "documentation"])
        .args(provider_args)
        .output()
        .unwrap();
    assert_cli_failure(&output, 64, "USAGE_ERROR", "search").to_string()
}

#[test]
fn absent_search_credentials_identify_both_available_choices() {
    let message = missing_credential(&mut scout_with_clean_env(), &[]);
    for key in ["PARALLEL_API_KEY", "BRAVE_SEARCH_API_KEY"] {
        assert!(message.contains(key), "search: {message}");
    }
}

#[test]
fn explicit_provider_requires_its_own_key_even_when_the_other_key_exists() {
    for (provider, required, other) in [
        ("parallel", "PARALLEL_API_KEY", "BRAVE_SEARCH_API_KEY"),
        ("brave", "BRAVE_SEARCH_API_KEY", "PARALLEL_API_KEY"),
    ] {
        for other_key_present in [false, true] {
            let mut cmd = scout_with_clean_env();
            cmd.env("HTTPS_PROXY", "http://127.0.0.1:9")
                .env("HTTP_PROXY", "http://127.0.0.1:9")
                .env("SCOUT_MAX_RETRIES", "0")
                .env("SCOUT_SEARCH_TIMEOUT_SECS", "1");
            if other_key_present {
                cmd.env(other, "unused-test-key");
            }
            let message = missing_credential(&mut cmd, &["--provider", provider]);
            assert!(message.contains(required), "search {provider}: {message}");
            assert!(
                !message.contains("unexpected argument"),
                "the provider must parse before checking its credential: {message}"
            );
        }
    }
}

#[test]
fn search_help_document_provider_keys_and_manual_retry() {
    let help = common::help_text(scout_with_clean_env().arg("search"));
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
            "search help missing {required}: {help}"
        );
    }
}

#[test]
fn joint_announcements_can_be_found_across_publishers() {
    let help = common::help_text(scout_with_clean_env().arg("search"));
    assert!(help.contains("without a site: filter"), "{help}");
    assert!(help.contains("another signatory"), "{help}");
}

#[test]
fn blank_queries_fail_before_credential_lookup() {
    for queries in [&[""][..], &["　 "], &["valid", "  "], &["", "valid"]] {
        let output = scout_with_clean_env()
            .args(["--json", "search"])
            .args(queries)
            .output()
            .unwrap();
        let error = assert_cli_failure(&output, 64, "USAGE_ERROR", "search");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("no query provided"),
            "{error}"
        );
    }
}
