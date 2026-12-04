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
fn preflight_and_exclusive_create_agree_when_the_destination_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.png");
    ensure_new_file_can_be_created(Path::new("bare-name.png")).unwrap();
    ensure_new_file_can_be_created(&path).unwrap();
    fs::write(&path, b"earlier content").unwrap(); // Another writer finished after preflight.
    let missing = dir.path().join("absent").join("saved.png");
    for rejected in [&path, &missing] {
        for result in [
            ensure_new_file_can_be_created(rejected),
            save_new_file(rejected, b"image"),
        ] {
            let err = result.unwrap_err();
            assert_eq!(err.error_kind(), ErrorCode::IoError, "{err}");
        }
    }
    assert_eq!(fs::read(path).unwrap(), b"earlier content");
    assert!(!missing.parent().unwrap().exists());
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
