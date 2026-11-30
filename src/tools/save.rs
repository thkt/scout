use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use super::ScoutError;

pub(super) fn ensure_new_file_can_be_created(path: &Path) -> Result<(), ScoutError> {
    if path.symlink_metadata().is_ok() {
        return Err(already_exists(path));
    }
    let directory = match path.parent() {
        Some(parent) if !parent.is_empty() => parent,
        _ => Path::new("."),
    };
    if !directory.is_dir() {
        return Err(ScoutError::io_error(format!(
            "cannot write --output file {}: {} is not an existing directory",
            path.display(),
            directory.display()
        )));
    }
    Ok(())
}

pub(super) fn save_new_file(path: &Path, bytes: &[u8]) -> Result<(), ScoutError> {
    save_new_file_with(path, |file| file.write_all(bytes))
}

fn save_new_file_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<(), ScoutError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == ErrorKind::AlreadyExists {
                already_exists(path)
            } else {
                write_failure(path, &e)
            }
        })?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    written.map_err(|e| {
        let _ = fs::remove_file(path);
        write_failure(path, &e)
    })
}

fn already_exists(path: &Path) -> ScoutError {
    ScoutError::io_error(format!(
        "--output file already exists: {}; choose a path that does not exist",
        path.display()
    ))
}

fn write_failure(path: &Path, e: &io::Error) -> ScoutError {
    ScoutError::io_error(format!(
        "cannot write --output file {}: {e}",
        path.display()
    ))
}

#[cfg(all(test, unix))]
mod symlink_tests;
#[cfg(test)]
mod tests;
