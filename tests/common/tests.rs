use super::common::{assert_proxy_was_dialed, scout_with_env, set_coverage_profile};
use std::ffi::OsStr;
use std::sync::atomic::AtomicUsize;

/// [T-C035] [T-C036] Child coverage follows the caller's profile setting, including absence.
#[test]
fn child_coverage_profile_matches_the_caller() {
    for profile in [None, Some("/tmp/scout-123.profraw")] {
        let mut cmd = scout_with_env("/usr/bin");
        set_coverage_profile(&mut cmd, profile);
        let actual = cmd
            .get_envs()
            .find(|(key, _)| *key == OsStr::new("LLVM_PROFILE_FILE"));
        assert_eq!(
            actual.map(|(_, value)| value),
            profile.map(|p| Some(OsStr::new(p)))
        );
    }
}

/// [T-C037]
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
