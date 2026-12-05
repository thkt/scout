use super::common::{assert_proxy_was_dialed, scout_with_profile};
use std::ffi::OsStr;
use std::sync::atomic::AtomicUsize;

#[test]
fn child_coverage_profile_matches_the_caller() {
    for profile in [None, Some("/tmp/scout-123.profraw")] {
        let cmd = scout_with_profile(profile);
        let actual = cmd
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("LLVM_PROFILE_FILE"));
        assert_eq!(
            actual.map(|(_, value)| value),
            profile.map(|p| Some(OsStr::new(p)))
        );
    }
}

#[test]
#[should_panic(expected = "stdout asserted below did not come from the fixture")]
fn zero_connections_panics_with_the_given_consequence() {
    let connection_count = AtomicUsize::new(0);
    assert_proxy_was_dialed(
        &connection_count,
        "some context",
        "stdout asserted below did not come from the fixture",
    );
}

#[test]
#[should_panic(expected = "must be valid JSON")]
fn invalid_utf8_inside_a_diagnostic_is_rejected() {
    super::common::parse_envelope(b"info\n{\"error\":\"\xff\"}\n", "damaged diagnostic");
}
