//! Crash-safe file replacement for the on-disk caches.
//!
//! `std::fs::write` truncates the destination and then fills it in, so a crash
//! or power loss part-way through leaves a short file under the final name.
//! Cache entries are content-addressed and written once, so a truncated one
//! would be served forever. Writing to a sibling temp file and renaming it over
//! the destination means the final name only ever holds a complete file.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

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
    let temp = parent.join(temp_name(&name.to_string_lossy()));

    let result = write_and_sync(&temp, bytes).and_then(|_| std::fs::rename(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// The sibling temp name for a destination called `name`.
fn temp_name(name: &str) -> String {
    format!(".{name}.{}.tmp", uuid::Uuid::new_v4())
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

/// Delete temp files that an interrupted [`write_atomic`] left in `dir`.
///
/// `write_atomic` removes its temp file when a step fails, but not when the
/// process is killed or the machine loses power part-way through. Nothing reads
/// those leftovers and the caches are never pruned, so each one (a decode blob
/// can be hundreds of megabytes) would stay on disk for good.
///
/// Only names of the exact `.<name>.<uuid>.tmp` shape are touched, and only
/// once they are older than `min_age`, so a write still in flight in another
/// running instance is left alone. Returns how many files were removed.
pub fn remove_stale_temps(dir: &Path, min_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        if !is_temp_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= min_age);
        if old_enough && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Whether `name` is a temp name as built by [`write_atomic`].
fn is_temp_name(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .and_then(|rest| rest.rsplit_once('.'))
        .is_some_and(|(dest, id)| !dest.is_empty() && uuid::Uuid::parse_str(id).is_ok())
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

    /// A write that was killed before its rename leaves its temp file behind.
    /// The next start sweeps it up, without touching cache entries, a write
    /// that may still be running, or files that merely look similar.
    #[test]
    fn stale_temp_files_are_swept_but_nothing_else_is() {
        let dir = scratch_dir();
        let hour = Duration::from_secs(3600);
        let aged = |name: &str, age: Duration| {
            let path = dir.join(name);
            std::fs::write(&path, b"partial").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        let id = uuid::Uuid::new_v4();
        let stale = format!(".abc.bin.{id}.tmp");
        let in_flight = format!(".def.png.{}.tmp", uuid::Uuid::new_v4());
        aged(&stale, hour * 2);
        aged(&in_flight, Duration::ZERO);
        aged("abc.bin", hour * 2);
        aged(".hidden.tmp", hour * 2);
        aged(".abc.bin.not-a-uuid.tmp", hour * 2);
        aged(&format!("abc.bin.{id}.tmp"), hour * 2);

        assert_eq!(remove_stale_temps(&dir, hour), 1);

        let mut kept = vec![
            ".abc.bin.not-a-uuid.tmp".to_string(),
            ".hidden.tmp".to_string(),
            "abc.bin".to_string(),
            format!("abc.bin.{id}.tmp"),
            in_flight,
        ];
        kept.sort();
        assert_eq!(entries(&dir), kept);
        assert_eq!(remove_stale_temps(&dir.join("no-such-dir"), hour), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The sweep has to recognise exactly the names `write_atomic` creates.
    #[test]
    fn sweep_recognises_the_names_write_atomic_uses() {
        assert!(is_temp_name(&temp_name("abc.bin")));
        assert!(is_temp_name(&temp_name("0f3a-9.png")));
        assert!(!is_temp_name("abc.bin"));
        assert!(!is_temp_name(&temp_name("")));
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
