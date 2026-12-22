mod common;

use common::{assert_cli_failure, scout_with_clean_env};
#[test]
fn search_requires_parallel_and_rejects_removed_provider_flag() {
    let output = scout_with_clean_env()
        .env("BRAVE_SEARCH_API_KEY", "unused")
        .args(["--json", "search", "documentation"])
        .output()
        .unwrap();
    let err = assert_cli_failure(&output, 64, "USAGE_ERROR", "search");
    assert!(
        err["message"]
            .as_str()
            .unwrap()
            .contains("PARALLEL_API_KEY")
    );
    let help = common::help_text(scout_with_clean_env().arg("search"));
    assert!(help.contains("PARALLEL_API_KEY"));
    assert!(!help.contains("--provider") && !help.contains("BRAVE_SEARCH_API_KEY"));
    let output = scout_with_clean_env()
        .args(["search", "test", "--provider", "brave"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(64));
    assert!(String::from_utf8_lossy(&output.stderr).contains("--provider"));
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
