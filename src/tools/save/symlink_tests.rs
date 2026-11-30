use std::os::unix::fs::symlink;

use super::ensure_new_file_can_be_created;
use crate::envelope::ErrorCode;

#[test]
fn pre_download_check_rejects_a_dangling_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("dangling.png");
    symlink(dir.path().join("missing-target.png"), &link).unwrap();

    let err = ensure_new_file_can_be_created(&link).unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
}
