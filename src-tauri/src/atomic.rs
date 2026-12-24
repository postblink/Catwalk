//! Crash-safe file replacement for the on-disk caches.
//!
//! `std::fs::write` truncates the destination and then fills it in, so a crash
//! or power loss part-way through leaves a short file under the final name.
//! Cache entries are content-addressed and written once, so a truncated one
//! would be served forever. Writing to a sibling temp file and renaming it over
//! the destination means the final name only ever holds a complete file.

use std::io::Write;
use std::path::Path;

/// Write `bytes` to `path` so that `path` holds either its previous contents or
/// all of `bytes`, never something in between.
///
/// The temp file lives in the same directory as `path` (a rename is only atomic
/// within one filesystem) and is removed again if anything fails.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let invalid = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, what);
    let parent = path
        .parent()
        .ok_or_else(|| invalid("destination has no parent directory"))?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid("destination has no file name"))?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));

    let result = write_and_sync(&temp, bytes).and_then(|_| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn write_and_sync(temp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temp)?;
    file.write_all(bytes)?;
    // Data must be on disk before the rename, or a crash could still leave the
    // final name pointing at an empty file.
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("catwalk-atomic-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writes_new_and_replaces_existing_without_leftovers() {
        let dir = scratch_dir();
        let dest = dir.join("abc.bin");

        write_atomic(&dest, b"first").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"first");

        write_atomic(&dest, b"second, longer").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"second, longer");

        assert_eq!(entries(&dir), ["abc.bin"], "no temp file is left behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The destination is swapped in whole rather than rewritten in place: a
    /// reader that already has the old file open keeps seeing all of the old
    /// contents, so nobody can observe a half-written file.
    #[cfg(unix)]
    #[test]
    fn replaces_the_file_instead_of_rewriting_it_in_place() {
        use std::io::Read;

        let dir = scratch_dir();
        let dest = dir.join("abc.png");
        std::fs::write(&dest, b"old contents").unwrap();
        let mut reader = std::fs::File::open(&dest).unwrap();

        write_atomic(&dest, b"new").unwrap();

        let mut seen = Vec::new();
        reader.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"old contents");
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn failed_write_removes_its_temp_file() {
        let dir = scratch_dir();
        // A non-empty directory cannot be replaced by a file, so the final
        // rename fails after the temp file has been written.
        let dest = dir.join("occupied");
        std::fs::create_dir(&dest).unwrap();
        std::fs::write(dest.join("keep"), b"x").unwrap();

        assert!(write_atomic(&dest, b"data").is_err());

        assert_eq!(entries(&dir), ["occupied"], "the temp file was cleaned up");
        assert_eq!(std::fs::read(dest.join("keep")).unwrap(), b"x");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_directory_is_an_error_not_a_panic() {
        let dir = scratch_dir();
        let dest = dir.join("no-such-dir").join("abc.bin");
        assert!(write_atomic(&dest, b"data").is_err());
        assert!(entries(&dir).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
