use crate::disk::{self, Folder};
use crate::error::{AppError, AppResult};
use crate::AppState;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::path::{Path, PathBuf};
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub created_at: String,
    /// Whether `root_path` is still a readable directory. The path is only
    /// validated when a library is CREATED, so a folder that is later moved,
    /// renamed, or left on an unplugged drive would otherwise surface as a
    /// per-model "not found" on every click rather than one clear explanation.
    pub root_exists: bool,
    /// The folder didn't answer in time, which is what a sleeping or
    /// disconnected NAS looks like. `root_exists` is false as well.
    pub root_silent: bool,
    pub root_denied: bool,
}

#[tauri::command]
pub async fn list_libraries(state: State<'_, AppState>) -> AppResult<Vec<Library>> {
    let pool = state.db.lock().await.pool.clone();
    let rows = sqlx::query_as::<_, (String, String, String, String)>(
        "SELECT id, name, root_path, created_at FROM libraries ORDER BY created_at ASC",
    )
    .fetch_all(&pool)
    .await?;

    // All at once, so several silent drives take no longer than one.
    let checks: Vec<_> = rows
        .iter()
        .map(|(id, _, root_path, _)| (id.clone(), PathBuf::from(root_path)))
        .map(|(id, root)| tokio::spawn(async move { disk::check_library(id, &root).await }))
        .collect();
    let mut libraries = Vec::with_capacity(rows.len());
    for ((id, name, root_path, created_at), check) in rows.into_iter().zip(checks) {
        let folder = check.await.unwrap_or(Folder::Silent);
        libraries.push(Library {
            id,
            name,
            root_path,
            created_at,
            root_exists: folder == Folder::Ready,
            root_silent: folder == Folder::Silent,
            root_denied: folder == Folder::Denied,
        });
    }
    Ok(libraries)
}

/// Check that `root_path` is a folder no other library already uses.
async fn check_root(pool: &SqlitePool, root_path: &str, own_id: Option<&str>) -> AppResult<()> {
    let path = Path::new(root_path);
    match disk::check(path).await {
        Folder::Ready => {}
        Folder::Denied => return Err(disk::denied(path)),
        Folder::Silent => return Err(disk::silent(path)),
        Folder::Gone => {
            return Err(AppError::InvalidInput(if path.exists() {
                format!("Path is not a directory: {root_path}")
            } else {
                format!("Path does not exist: {root_path}")
            }))
        }
    }

    // Compare real locations, so a symlink or trailing slash doesn't slip by.
    // A drive that isn't answering can only be compared by its path.
    async fn real(path: PathBuf) -> PathBuf {
        if disk::check(&path).await != Folder::Ready {
            return path;
        }
        let found = path.clone();
        disk::in_background(move || Ok(found.canonicalize()?))
            .await
            .unwrap_or(path)
    }
    let wanted = real(path.to_path_buf()).await;
    let others: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id, name, root_path FROM libraries")
            .fetch_all(pool)
            .await?;
    for (id, name, root) in others {
        if own_id != Some(id.as_str()) && real(root.into()).await == wanted {
            return Err(AppError::InvalidInput(format!(
                "The library \"{name}\" already uses that folder"
            )));
        }
    }
    Ok(())
}

fn check_name(name: &str) -> AppResult<&str> {
    match name.trim() {
        "" => Err(AppError::InvalidInput("Library name is required".into())),
        name => Ok(name),
    }
}

#[tauri::command]
pub async fn create_library(
    state: State<'_, AppState>,
    name: String,
    root_path: String,
) -> AppResult<Library> {
    let pool = state.db.lock().await.pool.clone();
    create(&pool, &name, &root_path).await
}

async fn create(pool: &SqlitePool, name: &str, root_path: &str) -> AppResult<Library> {
    let name = check_name(name)?;
    check_root(pool, root_path, None).await?;

    let id = Uuid::new_v4().to_string();
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    crate::mac_access::remember(&id, root_path).await?;
    let created_at = sqlx::query_scalar::<_, String>(
        "INSERT INTO libraries (id, name, root_path) VALUES (?, ?, ?) RETURNING created_at",
    )
    .bind(&id)
    .bind(name)
    .bind(root_path)
    .fetch_one(pool)
    .await;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if created_at.is_err() {
        crate::mac_access::forget(&id, root_path);
    }
    let created_at = created_at?;

    Ok(Library {
        id,
        name: name.to_string(),
        root_path: root_path.to_string(),
        created_at,
        // Checked just above.
        root_exists: true,
        root_silent: false,
        root_denied: false,
    })
}

#[tauri::command]
pub async fn rename_library(
    state: State<'_, AppState>,
    library_id: String,
    name: String,
) -> AppResult<()> {
    let pool = state.db.lock().await.pool.clone();
    rename(&pool, &library_id, &name).await
}

async fn rename(pool: &SqlitePool, id: &str, name: &str) -> AppResult<()> {
    let updated =
        sqlx::query("UPDATE libraries SET name = ?, updated_at = datetime('now') WHERE id = ?")
            .bind(check_name(name)?)
            .bind(id)
            .execute(pool)
            .await?;
    found(updated.rows_affected())
}

/// How well a folder matches what a library has indexed.
#[derive(Debug, PartialEq, Serialize)]
pub struct FolderMatch {
    pub indexed: usize,
    /// Indexed files that exist at the same relative path in the folder.
    pub found: usize,
}

/// Compare a folder with a library's index before pointing the library at it.
#[tauri::command]
pub async fn check_library_folder(
    state: State<'_, AppState>,
    library_id: String,
    root_path: String,
) -> AppResult<FolderMatch> {
    let pool = state.db.lock().await.pool.clone();
    check_folder(&pool, &library_id, &root_path).await
}

async fn check_folder(pool: &SqlitePool, id: &str, root_path: &str) -> AppResult<FolderMatch> {
    check_root(pool, root_path, Some(id)).await?;
    let paths: Vec<String> =
        sqlx::query_scalar("SELECT relative_path FROM models WHERE library_id = ?")
            .bind(id)
            .fetch_all(pool)
            .await?;
    let root = PathBuf::from(root_path);
    disk::in_background(move || {
        Ok(FolderMatch {
            indexed: paths.len(),
            found: paths.iter().filter(|p| root.join(p).is_file()).count(),
        })
    })
    .await
}

/// Point a library at another folder. The index is left alone: the next scan
/// matches files by path, then by content, and marks the rest as missing.
#[tauri::command]
pub async fn relocate_library(
    state: State<'_, AppState>,
    library_id: String,
    root_path: String,
) -> AppResult<()> {
    let pool = state.db.lock().await.pool.clone();
    relocate(&pool, &library_id, &root_path).await
}

async fn relocate(pool: &SqlitePool, id: &str, root_path: &str) -> AppResult<()> {
    check_root(pool, root_path, Some(id)).await?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    let previous = sqlx::query_scalar::<_, String>("SELECT root_path FROM libraries WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    crate::mac_access::remember(id, root_path).await?;
    let updated = sqlx::query(
        "UPDATE libraries SET root_path = ?, updated_at = datetime('now') WHERE id = ?",
    )
    .bind(root_path)
    .bind(id)
    .execute(pool)
    .await;
    let result = updated
        .map_err(AppError::from)
        .and_then(|row| found(row.rows_affected()));
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    if previous != root_path {
        crate::mac_access::forget(id, if result.is_ok() { &previous } else { root_path });
    }
    result
}

/// Forget a library, its index and its models' tags. Files are not touched.
#[tauri::command]
pub async fn remove_library(state: State<'_, AppState>, library_id: String) -> AppResult<()> {
    let pool = state.db.lock().await.pool.clone();
    remove(&pool, &library_id).await
}

async fn remove(pool: &SqlitePool, id: &str) -> AppResult<()> {
    // Models, metadata and model tags go with it through ON DELETE CASCADE.
    let _removed =
        sqlx::query_scalar::<_, String>("DELETE FROM libraries WHERE id = ? RETURNING root_path")
            .bind(id)
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::NotFound)?;
    #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
    crate::mac_access::forget(id, &_removed);
    Ok(())
}

fn found(rows: u64) -> AppResult<()> {
    if rows == 0 {
        return Err(AppError::NotFound);
    }
    Ok(())
}

#[tauri::command]
pub async fn create_library_dir(parent: String, name: String) -> AppResult<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Folder name is required".into()));
    }
    if trimmed.contains(['/', '\\']) {
        return Err(AppError::InvalidInput(
            "Folder name cannot contain path separators".into(),
        ));
    }

    let parent_path = PathBuf::from(&parent);
    if !parent_path.is_dir() {
        return Err(AppError::InvalidInput(format!(
            "Parent directory does not exist: {parent}"
        )));
    }

    let target = parent_path.join(trimmed);
    if target.exists() {
        return Err(AppError::InvalidInput(format!(
            "Folder already exists: {}",
            target.display()
        )));
    }

    std::fs::create_dir_all(&target)?;
    Ok(target.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memory_pool;
    use crate::scanner::{scan_library, ScanResult};

    struct Folders {
        base: PathBuf,
        thumbs: PathBuf,
    }

    impl Folders {
        fn new() -> Self {
            let base = std::env::temp_dir().join(format!("catwalk-libs-{}", Uuid::new_v4()));
            let thumbs = base.join("thumbs");
            std::fs::create_dir_all(&thumbs).unwrap();
            Self { base, thumbs }
        }

        /// A folder holding the given OBJ files as (relative path, contents).
        fn library(&self, name: &str, files: &[(&str, &str)]) -> String {
            let root = self.base.join(name);
            std::fs::create_dir_all(&root).unwrap();
            for (path, contents) in files {
                let path = root.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, contents).unwrap();
            }
            root.to_string_lossy().into_owned()
        }

        async fn scan(&self, pool: &SqlitePool, library_id: &str) -> ScanResult {
            scan_library(pool, library_id, &self.thumbs, |_| {})
                .await
                .unwrap()
        }
    }

    impl Drop for Folders {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.base).ok();
        }
    }

    async fn tag_all(pool: &SqlitePool, library_id: &str) {
        sqlx::query("INSERT OR IGNORE INTO tags (id, name) VALUES ('mine', 'Mine')")
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id) \
             SELECT id, 'mine' FROM models WHERE library_id = ?",
        )
        .bind(library_id)
        .execute(pool)
        .await
        .unwrap();
    }

    async fn tagged(pool: &SqlitePool, library_id: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM model_tags mt JOIN models m ON m.id = mt.model_id \
             WHERE mt.tag_id = 'mine' AND m.library_id = ? AND m.missing_since IS NULL",
        )
        .bind(library_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn relocating_keeps_all_organization() {
        let pool = memory_pool().await;
        let dirs = Folders::new();
        let files = [("a.obj", "v 0 0 0\n"), ("sub/b.obj", "v 1 0 0\n")];
        let old = dirs.library("old", &files);
        let lib = create(&pool, "Models", &old).await.unwrap();
        dirs.scan(&pool, &lib.id).await;
        tag_all(&pool, &lib.id).await;

        // Copied to a new drive: same layout, new dates.
        let copy = dirs.library("copy", &files);
        for (path, _) in files {
            std::fs::File::options()
                .write(true)
                .open(Path::new(&copy).join(path))
                .unwrap()
                .set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        let all = FolderMatch {
            indexed: 2,
            found: 2,
        };
        assert_eq!(check_folder(&pool, &lib.id, &copy).await.unwrap(), all);
        relocate(&pool, &lib.id, &copy).await.unwrap();
        let r = dirs.scan(&pool, &lib.id).await;
        assert_eq!((r.added, r.updated, r.missing), (0, 0, 0));
        assert_eq!(tagged(&pool, &lib.id).await, 2);

        // Picking the parent folder shifts every path; contents still match.
        let nested = [("in/a.obj", "v 0 0 0\n"), ("in/sub/b.obj", "v 1 0 0\n")];
        let parent = dirs.library("parent", &nested);
        let none = FolderMatch {
            indexed: 2,
            found: 0,
        };
        assert_eq!(check_folder(&pool, &lib.id, &parent).await.unwrap(), none);
        relocate(&pool, &lib.id, &parent).await.unwrap();
        let r = dirs.scan(&pool, &lib.id).await;
        assert_eq!((r.moved, r.added, r.missing), (2, 0, 0));
        assert_eq!(tagged(&pool, &lib.id).await, 2);
    }

    #[tokio::test]
    async fn choosing_the_wrong_folder_can_be_undone() {
        let pool = memory_pool().await;
        let dirs = Folders::new();
        let right = dirs.library("right", &[("a.obj", "v 0 0 0\n")]);
        let wrong = dirs.library("wrong", &[("other.obj", "v 9 9 9\n")]);
        let lib = create(&pool, "Models", &right).await.unwrap();
        dirs.scan(&pool, &lib.id).await;
        tag_all(&pool, &lib.id).await;

        relocate(&pool, &lib.id, &wrong).await.unwrap();
        let r = dirs.scan(&pool, &lib.id).await;
        assert_eq!((r.added, r.missing), (1, 1));
        relocate(&pool, &lib.id, &right).await.unwrap();
        dirs.scan(&pool, &lib.id).await;
        assert_eq!(tagged(&pool, &lib.id).await, 1);
    }

    #[tokio::test]
    async fn removing_a_library_leaves_files_and_other_libraries_alone() {
        let pool = memory_pool().await;
        let dirs = Folders::new();
        let one = dirs.library("one", &[("a.obj", "v 0 0 0\n")]);
        let two = dirs.library("two", &[("a.obj", "v 0 0 0\n")]);
        let first = create(&pool, "One", &one).await.unwrap();
        let second = create(&pool, "Two", &two).await.unwrap();
        for lib in [&first, &second] {
            dirs.scan(&pool, &lib.id).await;
            tag_all(&pool, &lib.id).await;
        }

        remove(&pool, &first.id).await.unwrap();

        let left: Vec<String> = sqlx::query_scalar("SELECT library_id FROM models")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, std::slice::from_ref(&second.id));
        let tags: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM model_tags")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!((tags, tagged(&pool, &second.id).await), (1, 1));
        assert!(Path::new(&one).join("a.obj").is_file());
        assert!(matches!(
            remove(&pool, &first.id).await,
            Err(AppError::NotFound)
        ));
    }

    #[tokio::test]
    async fn a_folder_belongs_to_one_library() {
        let pool = memory_pool().await;
        let dirs = Folders::new();
        let one = dirs.library("one", &[]);
        let two = dirs.library("two", &[]);
        let first = create(&pool, "One", &one).await.unwrap();
        let second = create(&pool, "Two", &two).await.unwrap();

        assert!(create(&pool, "Again", &format!("{one}/")).await.is_err());
        assert!(relocate(&pool, &second.id, &one).await.is_err());
        // Its own folder is fine, and so is any name but a blank one.
        relocate(&pool, &first.id, &one).await.unwrap();
        rename(&pool, &first.id, "  Minis ").await.unwrap();
        assert!(rename(&pool, &first.id, "  ").await.is_err());
        let name: String = sqlx::query_scalar("SELECT name FROM libraries WHERE id = ?")
            .bind(&first.id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(name, "Minis");
    }
}
