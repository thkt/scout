use std::os::unix::fs::symlink;

use super::{ensure_new_file_can_be_created, save_new_file};
use crate::envelope::ErrorCode;

#[test]
fn pre_download_check_rejects_a_dangling_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("dangling.png");
    let target = dir.path().join("missing-target.png");
    symlink(&target, &link).unwrap();

    for result in [
        ensure_new_file_can_be_created(&link),
        save_new_file(&link, b"image"),
    ] {
        let err = result.unwrap_err();
        assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
    }
    assert_eq!(link.read_link().unwrap(), target);
    assert!(!target.exists());
}
