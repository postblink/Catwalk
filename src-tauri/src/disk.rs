//! Library folders that may be on a NAS or another network drive.
//!
//! When such a drive is mounted but its other end is asleep, switched off or
//! out of reach, any question about a file on it can hang for minutes. So the
//! folder is asked first, with a time limit, and file work happens on threads of
//! its own, where a wait holds up nothing else.

use crate::error::{AppError, AppResult};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// A local folder answers in microseconds and a NAS in milliseconds.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Ready,
    /// The directory may exist, but this process cannot list it.
    Denied,
    /// Not there, or not a folder.
    Gone,
    /// No answer yet. Nothing can be said about what's in it.
    Silent,
}

/// Folders with a question still open. Asking again would only tie up another
/// thread, so they count as silent until the first question is answered.
static UNANSWERED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn unanswered() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    UNANSWERED.lock().unwrap_or_else(PoisonError::into_inner)
}

pub async fn check(folder: &Path) -> Folder {
    ask(folder, PATIENCE, readable).await
}

pub async fn check_library(_id: String, folder: &Path) -> Folder {
    ask(folder, PATIENCE, move |path| {
        #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
        if !crate::mac_access::resume(&_id, path.to_str().unwrap_or_default()) {
            return without_scope(path);
        }
        readable(path)
    })
    .await
}

#[cfg(any(test, all(target_os = "macos", feature = "mac-app-store")))]
fn without_scope(path: &Path) -> Folder {
    // A disconnected volume can also prevent bookmark resolution. Only an
    // explicit missing path can change the diagnosis, never grant access.
    match std::fs::read_dir(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Folder::Gone,
        _ => Folder::Denied,
    }
}

fn readable(path: &Path) -> Folder {
    match std::fs::read_dir(path) {
        Ok(_) => Folder::Ready,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Folder::Denied,
        Err(_) => Folder::Gone,
    }
}

async fn ask(
    folder: &Path,
    patience: Duration,
    probe: impl FnOnce(&Path) -> Folder + Send + 'static,
) -> Folder {
    if unanswered().contains(folder) {
        return Folder::Silent;
    }
    let answered = Arc::new(AtomicBool::new(false));
    let question = tokio::task::spawn_blocking({
        let (folder, answered) = (folder.to_path_buf(), answered.clone());
        move || {
            let ready = probe(&folder);
            let mut open = unanswered();
            answered.store(true, Ordering::Relaxed);
            open.remove(&folder);
            ready
        }
    });
    match tokio::time::timeout(patience, question).await {
        Ok(Ok(status)) => status,
        Ok(_) => Folder::Gone,
        Err(_) => {
            let mut open = unanswered();
            // Unless the answer came in just now.
            if !answered.load(Ordering::Relaxed) {
                open.insert(folder.to_path_buf());
            }
            Folder::Silent
        }
    }
}

/// Go on only if the folder is there and answering.
pub async fn require(folder: &Path) -> AppResult<()> {
    match check(folder).await {
        Folder::Ready => Ok(()),
        Folder::Denied => Err(denied(folder)),
        Folder::Gone => Err(AppError::NotFound),
        Folder::Silent => Err(silent(folder)),
    }
}

pub fn denied(folder: &Path) -> AppError {
    AppError::InvalidInput(format!(
        "Catwalk needs permission to read {}. Check folder access and try again.",
        folder.display()
    ))
}

pub fn silent(folder: &Path) -> AppError {
    AppError::InvalidInput(format!(
        "{} isn't answering. If it's on a NAS or another network drive, check that it's on and connected, then try again",
        folder.display()
    ))
}

/// Do file work on a thread of its own.
pub async fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Other(e.to_string()))?
}

/// The same for work that also uses the database, such as a scan.
pub async fn in_background_async<T, F>(work: impl FnOnce() -> F + Send + 'static) -> AppResult<T>
where
    T: Send + 'static,
    F: std::future::Future<Output = AppResult<T>>,
{
    let runtime = tokio::runtime::Handle::current();
    in_background(move || runtime.block_on(work())).await
}

/// Folders that NAS systems, Windows and Linux keep for themselves: recycle
/// bins, snapshots and thumbnails. Hidden ones are skipped by their dot.
const SYSTEM_FOLDERS: &[&str] = &[
    "#recycle",
    "#snapshot",
    "@eaDir",
    "@Recycle",
    "@Recently-Snapshot",
    "$RECYCLE.BIN",
    "System Volume Information",
    "lost+found",
];

pub fn is_system_folder(name: &str) -> bool {
    SYSTEM_FOLDERS
        .iter()
        .any(|folder| folder.eq_ignore_ascii_case(name))
}

/// Whether a path inside a library leads through one of those folders.
pub fn in_system_folder(relative_path: &str) -> bool {
    let mut folders = relative_path.split('/');
    folders.next_back();
    folders.any(is_system_folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn missing_volume_is_not_a_revoked_grant() {
        let dir = std::env::temp_dir();
        assert_eq!(without_scope(&dir), Folder::Denied);
        let missing = dir.join(uuid::Uuid::new_v4().to_string());
        assert_eq!(without_scope(&missing), Folder::Gone);
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn permission_denied_is_not_missing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("catwalk-denied-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = std::fs::read_dir(&dir).is_err();
        let answer = check(&dir).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir(&dir).unwrap();
        if denied {
            assert_eq!(answer, Folder::Denied);
        }
    }

    #[tokio::test]
    async fn a_folder_is_ready_or_gone() {
        let dir = std::env::temp_dir().join(format!("catwalk-disk-{}", uuid::Uuid::new_v4()));
        assert_eq!(check(&dir).await, Folder::Gone);
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(check(&dir).await, Folder::Ready);
        std::fs::write(dir.join("file"), "x").unwrap();
        assert_eq!(check(&dir.join("file")).await, Folder::Gone);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn a_silent_folder_is_asked_once_and_noticed_when_it_returns() {
        let folder = PathBuf::from("/nas/that/hangs");
        let (wake, asleep) = channel::<()>();
        let short = Duration::from_millis(30);
        let first = ask(&folder, short, move |_| {
            asleep.recv().unwrap();
            Folder::Ready
        })
        .await;
        assert_eq!(first, Folder::Silent);
        // Nobody is asked while the first question is open.
        let second = ask(&folder, short, |_| panic!("asked twice")).await;
        assert_eq!(second, Folder::Silent);
        assert!(require(&folder).await.is_err());

        wake.send(()).unwrap();
        while unanswered().contains(&folder) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(ask(&folder, short, |_| Folder::Ready).await, Folder::Ready);
    }

    #[test]
    fn system_folders_are_told_from_ordinary_ones() {
        for path in [
            "#recycle/dragon.stl",
            "Minis/@eaDir/dragon.stl/thumb.stl",
            "$Recycle.Bin/S-1-5/x.stl",
            "@recycle/x.3mf",
        ] {
            assert!(in_system_folder(path), "{path}");
        }
        for path in ["recycle/dragon.stl", "Minis/#recycle", "a/b.stl", "x.stl"] {
            assert!(!in_system_folder(path), "{path}");
        }
    }
}
