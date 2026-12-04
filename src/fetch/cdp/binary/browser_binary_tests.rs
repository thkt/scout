use super::*;
use std::assert_matches;
use std::env;

#[test]
fn no_browser_in_env_or_known_paths_returns_not_found() {
    let result = resolve_browser_binary_from(&[] as &[&Path]);
    assert_matches!(
        result,
        Err(BrowserError::NotFound),
        "expected NotFound, got: {result:?}"
    );
}

#[test]
fn finds_binary_at_known_path() {
    let existing = env::current_exe().unwrap();
    let result = resolve_browser_binary_from(&[existing.as_path()]);
    assert!(result.is_ok());
    assert_eq!(result.unwrap(), existing);
}

#[cfg(unix)]
#[test]
fn first_available_candidate_wins_across_command_and_path_forms() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("missing");
    let existing = env::current_exe().unwrap();
    let shell = Path::new("sh");
    let found = resolve_browser_binary_from(&[shell]).unwrap();
    assert_eq!(
        resolve_browser_binary_from(&[&absent, shell, &existing]).unwrap(),
        found
    );
    assert_eq!(
        resolve_browser_binary_from(&[&absent, &existing, shell]).unwrap(),
        existing
    );
}
