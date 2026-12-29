mod common;

use common::{assert_cli_failure, scout_with_clean_env};

#[test]
fn search_help_describes_credentials_and_query_strategy() {
    let help = common::help_text(scout_with_clean_env().arg("search"));
    assert!(help.contains("PARALLEL_API_KEY"));
    assert!(help.contains("without a site: filter"), "{help}");
    assert!(help.contains("another signatory"), "{help}");
    assert!(help.contains("omit guesses"), "{help}");
    let query = "METR 2025 developer task time";
    let objective = "Find the original study and its measured task times.";
    assert!(help.contains(&format!(
        r#"scout search "{query}" --objective "{objective}""#
    )));
    let output = scout_with_clean_env()
        .args(["--json", "search", query, "--objective", objective])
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
