mod common;

use common::{assert_cli_failure, scout_with_clean_env};

#[test]
fn search_requires_parallel_api_key() {
    let output = scout_with_clean_env()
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
}

#[test]
fn search_help_describes_credentials_and_cross_publisher_queries() {
    let help = common::help_text(scout_with_clean_env().arg("search"));
    assert!(help.contains("PARALLEL_API_KEY"));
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
