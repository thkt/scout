use std::fs;
use std::io;
use std::path::Path;

use super::{ensure_new_file_can_be_created, save_new_file, save_new_file_with};
use crate::envelope::ErrorCode;

#[track_caller]
fn assert_failed_save_is_removed(write: impl FnOnce(&mut fs::File) -> io::Result<()>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("partial.png");
    let err = save_new_file_with(&path, write).unwrap_err();
    assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
    assert!(!path.exists(), "partial file must be removed");
}

#[test]
fn failed_write_removes_the_file_it_created() {
    assert_failed_save_is_removed(|file| {
        io::Write::write_all(file, b"\x89PNG").expect("write a partial file");
        Err(io::Error::from(io::ErrorKind::StorageFull))
    });
}

#[cfg(unix)]
#[test]
fn failed_sync_removes_the_file_it_created() {
    use std::os::fd::OwnedFd;

    let (_reader, unsyncable_pipe_writer) = io::pipe().unwrap();
    assert_failed_save_is_removed(|file| {
        io::Write::write_all(file, b"written").expect("write before syncing");
        *file = fs::File::from(OwnedFd::from(unsyncable_pipe_writer));
        Ok(())
    });
}

#[test]
fn existing_file_is_not_replaced_at_write_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.png");
    fs::write(&path, b"earlier content").unwrap();

    let err = save_new_file(&path, b"\x89PNG").unwrap_err();

    assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
    assert_eq!(fs::read(&path).unwrap(), b"earlier content");
}

#[test]
fn pre_download_check_rejects_paths_that_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("existing.png");
    fs::write(&existing, b"earlier content").unwrap();

    for rejected in [existing, dir.path().join("absent").join("saved.png")] {
        let err = ensure_new_file_can_be_created(&rejected).unwrap_err();
        assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
    }
    ensure_new_file_can_be_created(&dir.path().join("new.png")).unwrap();
    ensure_new_file_can_be_created(Path::new("bare-name.png")).unwrap();
}

#[test]
fn output_file_is_opened_for_writing_only() {
    use std::io::Read;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image.png");
    save_new_file_with(&path, |file| {
        assert!(file.read(&mut [0]).is_err());
        io::Write::write_all(file, b"image")
    })
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"image");

    let mut read_write = fs::File::create_new(dir.path().join("read-write")).unwrap();
    assert_eq!(read_write.read(&mut [0]).unwrap(), 0);
}
