use super::*;
use std::os::unix::fs::PermissionsExt;
use tempfile::tempdir;

#[test]
fn path_search_skips_other_browsers_and_nonexecutables_and_uses_first_match() {
    let dirs = [tempdir().unwrap(), tempdir().unwrap(), tempdir().unwrap()];
    let path = env::join_paths(dirs.iter().map(tempfile::TempDir::path)).unwrap();
    fs::write(dirs[0].path().join("chromium"), "").unwrap();
    fs::write(dirs[0].path().join("lightpanda"), "").unwrap();
    assert!(find_lightpanda(&path).is_none());
    for dir in &dirs[1..] {
        let exe = dir.path().join("lightpanda");
        fs::write(&exe, "").unwrap();
        fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        find_lightpanda(&path),
        Some(fs::canonicalize(dirs[1].path().join("lightpanda")).unwrap())
    );
}
