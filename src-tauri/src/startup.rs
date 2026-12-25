//! Opening the library database at startup, and getting going again when it
//! can't be opened. Nothing here deletes a database: one that has to make way
//! is moved to a folder beside it.

use crate::error::{AppError, AppResult};
use crate::{atomic, db, tagging, AppState};
use serde::Serialize;
use sqlx::migrate::MigrateError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime, State};
use tokio::sync::Mutex;

const DATABASE: &str = "catwalk.db";

/// How old a leftover cache temp file must be before startup deletes it.
const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Why the database isn't open, if it isn't.
pub struct Startup {
    dir: PathBuf,
    failure: Mutex<Option<AppError>>,
}

/// What the window needs to explain a failed start and offer a way out.
#[derive(Debug, Serialize)]
pub struct StartupProblem {
    /// "newer" | "damaged" | "other"
    kind: &'static str,
    detail: String,
    database: String,
    /// Copies made before earlier upgrades, newest first.
    backups: Vec<DatabaseCopy>,
}

#[derive(Debug, Serialize)]
pub struct DatabaseCopy {
    file: String,
    saved_at: String,
}

/// Open the library database under `app_data_dir` and register the app state.
///
/// This has to finish before setup returns. The window calls `list_libraries`
/// as soon as it loads, and Tauri rejects a command whose state isn't managed
/// yet instead of queueing it. When the open ran in the background, a slow
/// first start (new profile, cold disk) lost that race and left the window on
/// "Loading…" for good.
pub fn init_state<R: Runtime>(app: &impl Manager<R>, app_data_dir: &Path) {
    let failure = tauri::async_runtime::block_on(open(app, app_data_dir)).err();
    app.manage(Startup {
        dir: app_data_dir.to_path_buf(),
        failure: Mutex::new(failure),
    });
}

async fn open<R: Runtime>(app: &impl Manager<R>, dir: &Path) -> AppResult<()> {
    std::fs::create_dir_all(dir).ok();
    let thumb_dir = dir.join("thumbnails");
    std::fs::create_dir_all(&thumb_dir).ok();
    let decode_dir = dir.join("decodes");
    std::fs::create_dir_all(&decode_dir).ok();
    // Clear temp files left by cache writes that a crash interrupted. The age
    // floor keeps a second running instance's in-flight writes safe.
    for dir in [&thumb_dir, &decode_dir] {
        let removed = atomic::remove_stale_temps(dir, STALE_TEMP_AGE);
        if removed > 0 {
            tracing::info!("removed {removed} stale temp file(s) from {dir:?}");
        }
    }

    let db_path = dir.join(DATABASE);
    let db = db::Db::open(&db_path).await.inspect_err(|e| {
        tracing::error!("failed to open database: {e:?}");
    })?;
    // Seed the curated tag vocabulary so well-known tag ids exist for
    // auto-tagging FK integrity and display.
    if let Err(e) = tagging::seed_vocabulary(&db.pool).await {
        tracing::error!("failed to seed tag vocabulary: {e:?}");
    }
    match tagging::drop_outdated_suggestions(&db.pool).await {
        Ok(0) => {}
        Ok(dropped) => tracing::info!("dropped {dropped} outdated tag suggestion(s)"),
        Err(e) => tracing::error!("failed to check old tag suggestions: {e:?}"),
    }
    app.manage(AppState {
        db: Arc::new(Mutex::new(db)),
        thumb_dir,
        decode_dir,
    });
    tracing::info!("database ready at {:?}", db_path);
    Ok(())
}

fn kind_of(error: &AppError) -> &'static str {
    let db = match error {
        // The database lists a schema change this build has never heard of.
        AppError::Migrate(MigrateError::VersionMissing(_)) => return "newer",
        AppError::Db(e)
        | AppError::Migrate(MigrateError::Execute(e) | MigrateError::ExecuteMigration(e, _)) => e,
        _ => return "other",
    };
    let code = db
        .as_database_error()
        .and_then(|e| e.code())
        .and_then(|code| code.parse::<i32>().ok());
    // SQLITE_CORRUPT and SQLITE_NOTADB; the high bits only add detail.
    match code.map(|code| code & 0xff) {
        Some(11 | 26) => "damaged",
        _ => "other",
    }
}

fn describe(dir: &Path, failure: &Option<AppError>) -> Option<StartupProblem> {
    failure.as_ref().map(|error| StartupProblem {
        kind: kind_of(error),
        detail: error.to_string(),
        database: dir.join(DATABASE).to_string_lossy().into_owned(),
        backups: upgrade_copies(dir),
    })
}

fn upgrade_copies(dir: &Path) -> Vec<DatabaseCopy> {
    let prefix = format!("{DATABASE}.before-v");
    let mut copies: Vec<DatabaseCopy> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            let version = file.strip_prefix(&prefix)?;
            if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let saved: chrono::DateTime<chrono::Utc> =
                entry.metadata().ok()?.modified().ok()?.into();
            Some(DatabaseCopy {
                file,
                saved_at: saved.to_rfc3339(),
            })
        })
        .collect();
    copies.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    copies
}

/// Move the database out of the way, into a new folder beside it.
///
/// SQLite's `-wal` and `-shm` files belong to one particular database. Left
/// behind, they would be applied to whatever takes its place, so either all of
/// them move or none do.
fn set_aside(dir: &Path) -> AppResult<()> {
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S%3f");
    let aside = dir.join(format!("set-aside-{stamp}"));
    std::fs::create_dir(&aside)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let name = format!("{DATABASE}{suffix}");
        let (from, to) = (dir.join(&name), aside.join(&name));
        match std::fs::rename(&from, &to) {
            Ok(()) => moved.push((from, to)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                for (from, to) in moved {
                    std::fs::rename(to, from).ok();
                }
                std::fs::remove_dir(&aside).ok();
                return Err(e.into());
            }
        }
    }
    tracing::info!("moved the database to {aside:?}");
    Ok(())
}

fn put_copy_in_place(dir: &Path, file: &str) -> AppResult<()> {
    if !upgrade_copies(dir).iter().any(|copy| copy.file == file) {
        return Err(AppError::NotFound);
    }
    // Copy first: if the disk is full, nothing has been moved yet.
    let incoming = dir.join(format!("{DATABASE}.incoming"));
    let placed = std::fs::copy(dir.join(file), &incoming)
        .map_err(AppError::from)
        .and_then(|_| set_aside(dir))
        .and_then(|()| Ok(std::fs::rename(&incoming, dir.join(DATABASE))?));
    if placed.is_err() {
        std::fs::remove_file(&incoming).ok();
    }
    placed
}

/// Run `prepare`, then try to open the database again. Does nothing once a
/// database is open, so a live one can never be moved.
async fn reopen<R: Runtime>(
    app: &impl Manager<R>,
    prepare: impl FnOnce(&Path) -> AppResult<()>,
) -> AppResult<Option<StartupProblem>> {
    let startup = app.state::<Startup>();
    let mut failure = startup.failure.lock().await;
    if failure.is_some() {
        prepare(&startup.dir)?;
        *failure = open(app, &startup.dir).await.err();
    }
    Ok(describe(&startup.dir, &failure))
}

#[tauri::command]
pub async fn startup_problem(startup: State<'_, Startup>) -> AppResult<Option<StartupProblem>> {
    let failure = startup.failure.lock().await;
    Ok(describe(&startup.dir, &failure))
}

#[tauri::command]
pub async fn retry_startup(app: AppHandle) -> AppResult<Option<StartupProblem>> {
    reopen(&app, |_| Ok(())).await
}

/// Go back to a copy made before an upgrade. The copy itself is kept.
#[tauri::command]
pub async fn restore_database_copy(
    app: AppHandle,
    file: String,
) -> AppResult<Option<StartupProblem>> {
    reopen(&app, |dir| put_copy_in_place(dir, &file)).await
}

/// Set the unusable database aside and begin with an empty one.
#[tauri::command]
pub async fn start_with_empty_database(app: AppHandle) -> AppResult<Option<StartupProblem>> {
    reopen(&app, set_aside).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::async_runtime::block_on;
    use tauri::test::{mock_app, MockRuntime};

    struct Profile(PathBuf);

    impl Profile {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("catwalk-startup-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A database holding one library called `name`, closed again.
        fn library(&self, name: &str) {
            block_on(async {
                let pool = db::Db::open(&self.0.join(DATABASE)).await.unwrap().pool;
                sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES (?1, ?1, '/x')")
                    .bind(name)
                    .execute(&pool)
                    .await
                    .unwrap();
                settle(&pool).await;
            });
        }

        /// Make the database look as if a later Catwalk had upgraded it.
        fn age_into_the_future(&self) {
            block_on(async {
                let pool = db::Db::open(&self.0.join(DATABASE)).await.unwrap().pool;
                sqlx::query(
                    "INSERT INTO _sqlx_migrations \
                     (version, description, installed_on, success, checksum, execution_time) \
                     SELECT 99, 'later', installed_on, success, checksum, execution_time \
                     FROM _sqlx_migrations LIMIT 1",
                )
                .execute(&pool)
                .await
                .unwrap();
                settle(&pool).await;
            });
        }

        fn set_aside(&self) -> Vec<PathBuf> {
            std::fs::read_dir(&self.0)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.to_string_lossy().contains("set-aside-"))
                .collect()
        }
    }

    /// Close a database with everything in its main file. SQLite may otherwise
    /// leave recent changes in `-wal`, which these tests don't copy.
    async fn settle(pool: &sqlx::SqlitePool) {
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
            .execute(pool)
            .await
            .unwrap();
        db::close(pool).await;
    }

    impl Drop for Profile {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn problem(app: &tauri::App<MockRuntime>) -> Option<StartupProblem> {
        block_on(startup_problem(app.state::<Startup>())).unwrap()
    }

    fn libraries(app: &tauri::App<MockRuntime>) -> Vec<String> {
        let state = app.state::<AppState>();
        block_on(async {
            let pool = state.db.lock().await.pool.clone();
            sqlx::query_scalar("SELECT name FROM libraries ORDER BY name")
                .fetch_all(&pool)
                .await
                .unwrap()
        })
    }

    fn close(app: &tauri::App<MockRuntime>) {
        if let Some(state) = app.try_state::<AppState>() {
            block_on(async { db::close(&state.db.lock().await.pool).await });
        }
    }

    /// The window asks for the library list the moment it loads, so the state
    /// has to exist by the time setup hands control back, not some time after.
    #[test]
    fn state_is_managed_as_soon_as_init_returns() {
        let profile = Profile::new();
        let app = mock_app();

        init_state(&app, &profile.0);

        let state = app
            .try_state::<AppState>()
            .expect("app state should be managed before init_state returns");
        let (libraries, tags): (i64, i64) = block_on(async {
            let db = state.db.lock().await;
            sqlx::query_as("SELECT (SELECT COUNT(*) FROM libraries), (SELECT COUNT(*) FROM tags)")
                .fetch_one(&db.pool)
                .await
                .unwrap()
        });
        assert_eq!(libraries, 0, "a new profile starts with no libraries");
        assert!(tags > 0, "the tag vocabulary should already be seeded");
        assert!(profile.0.join(DATABASE).is_file());
        assert!(state.thumb_dir.is_dir() && state.decode_dir.is_dir());
        assert!(problem(&app).is_none());
        close(&app);
    }

    /// A cache write killed before its rename leaves a temp file that nothing
    /// else would ever delete, so startup clears the old ones.
    #[test]
    fn startup_clears_temp_files_left_by_interrupted_cache_writes() {
        let profile = Profile::new();
        let id = uuid::Uuid::new_v4();
        let leftover = |sub: &str, name: &str, age: std::time::Duration| {
            std::fs::create_dir_all(profile.0.join(sub)).unwrap();
            let path = profile.0.join(sub).join(name);
            std::fs::write(&path, b"partial").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
            path
        };
        let old = STALE_TEMP_AGE * 2;
        let stale_decode = leftover("decodes", &format!(".abc.bin.{id}.tmp"), old);
        let stale_thumb = leftover("thumbnails", &format!(".abc.png.{id}.tmp"), old);
        let fresh = leftover(
            "decodes",
            &format!(".def.bin.{id}.tmp"),
            std::time::Duration::ZERO,
        );
        let cached = leftover("decodes", "abc.bin", old);
        let app = mock_app();

        init_state(&app, &profile.0);

        assert!(!stale_decode.exists() && !stale_thumb.exists());
        assert!(fresh.exists(), "a write that may still be running is kept");
        assert!(cached.exists(), "cache entries are never swept");
        close(&app);
    }

    #[test]
    fn trying_again_works_once_the_cause_is_gone() {
        let profile = Profile::new();
        profile.library("Mine");
        let good = std::fs::read(profile.0.join(DATABASE)).unwrap();
        std::fs::write(profile.0.join(DATABASE), b"not a database".repeat(999)).unwrap();
        let app = mock_app();
        init_state(&app, &profile.0);
        assert_eq!(problem(&app).unwrap().kind, "damaged");

        // Still broken: reported again, and nothing is moved.
        let again = block_on(reopen(&app, |_| Ok(()))).unwrap();
        assert_eq!(again.unwrap().kind, "damaged");
        assert!(profile.set_aside().is_empty());

        std::fs::write(profile.0.join(DATABASE), good).unwrap();
        assert!(block_on(reopen(&app, |_| Ok(()))).unwrap().is_none());
        assert_eq!(libraries(&app), ["Mine"]);
        close(&app);
    }

    #[test]
    fn a_newer_database_can_go_back_to_the_copy_from_before_the_upgrade() {
        let profile = Profile::new();
        profile.library("Before");
        let copy = "catwalk.db.before-v99";
        std::fs::copy(profile.0.join(DATABASE), profile.0.join(copy)).unwrap();
        profile.library("Later");
        profile.age_into_the_future();
        for decoy in ["catwalk.db.before-v2.tmp", "catwalk.db.before-v"] {
            std::fs::write(profile.0.join(decoy), b"").unwrap();
        }
        let app = mock_app();
        init_state(&app, &profile.0);

        let found = problem(&app).unwrap();
        assert_eq!(found.kind, "newer");
        let offered: Vec<_> = found.backups.iter().map(|b| b.file.as_str()).collect();
        assert_eq!(offered, [copy]);

        for elsewhere in ["../catwalk.db.before-v99", "catwalk.db.before-v7"] {
            assert!(block_on(reopen(&app, |dir| put_copy_in_place(dir, elsewhere))).is_err());
        }
        assert!(profile.set_aside().is_empty());

        // Left by a crash. It must move with the database it belongs to.
        std::fs::write(profile.0.join("catwalk.db-wal"), b"stale").unwrap();
        let after = block_on(reopen(&app, |dir| put_copy_in_place(dir, copy))).unwrap();
        assert!(after.is_none(), "{after:?}");
        assert_eq!(libraries(&app), ["Before"]);
        assert!(profile.0.join(copy).is_file(), "the copy is kept");
        let aside = &profile.set_aside()[0];
        assert!(aside.join(DATABASE).is_file());
        assert_eq!(
            std::fs::read(aside.join("catwalk.db-wal")).unwrap(),
            b"stale"
        );
        close(&app);
    }

    #[test]
    fn starting_empty_keeps_the_old_file_and_never_touches_a_working_one() {
        let profile = Profile::new();
        let broken = b"not a database".repeat(999);
        std::fs::write(profile.0.join(DATABASE), &broken).unwrap();
        let app = mock_app();
        init_state(&app, &profile.0);

        assert!(block_on(reopen(&app, set_aside)).unwrap().is_none());
        assert!(libraries(&app).is_empty());
        let aside = profile.set_aside();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].join(DATABASE)).unwrap(), broken);

        // A second click arrives after the database is already open.
        assert!(block_on(reopen(&app, set_aside)).unwrap().is_none());
        assert_eq!(profile.set_aside().len(), 1);
        close(&app);
    }
}
