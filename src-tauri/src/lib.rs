mod atomic;
mod backup;
mod collections;
mod db;
mod error;
mod libraries;
mod models;
mod parsers;
mod scanner;
mod slicers;
mod tagging;
mod tags;
mod vocab;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::Manager;
use tokio::sync::Mutex;

pub struct AppState {
    pub db: Arc<Mutex<db::Db>>,
    /// Content-addressed cache for extracted/rendered thumbnails.
    pub thumb_dir: PathBuf,
    /// Content-addressed cache for decoded geometry (the worker's parsed mesh
    /// buffers, serialized) so previews survive restarts without re-parsing.
    pub decode_dir: PathBuf,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Whether this install can replace itself in place.
///
/// On Linux only the AppImage can: a .deb or .rpm install belongs to the
/// system package manager, so those users are pointed at the release page
/// instead of being offered an install that would fail.
#[tauri::command]
fn can_self_update() -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    if cfg!(target_os = "linux") {
        return std::env::var_os("APPIMAGE").is_some();
    }
    true
}

/// How old a leftover cache temp file must be before startup deletes it.
const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// Open the library database under `app_data_dir` and register the app state.
///
/// This has to finish before setup returns. The window calls `list_libraries`
/// as soon as it loads, and Tauri rejects a command whose state isn't managed
/// yet instead of queueing it. When the open ran in the background, a slow
/// first start (new profile, cold disk) lost that race and left the window on
/// "Loading…" for good.
fn init_state<R: tauri::Runtime>(app: &tauri::App<R>, app_data_dir: &Path) {
    std::fs::create_dir_all(app_data_dir).ok();
    let db_path = app_data_dir.join("catwalk.db");
    let thumb_dir = app_data_dir.join("thumbnails");
    std::fs::create_dir_all(&thumb_dir).ok();
    let decode_dir = app_data_dir.join("decodes");
    std::fs::create_dir_all(&decode_dir).ok();
    // Clear temp files left by cache writes that a crash interrupted. The age
    // floor keeps a second running instance's in-flight writes safe.
    for dir in [&thumb_dir, &decode_dir] {
        let removed = atomic::remove_stale_temps(dir, STALE_TEMP_AGE);
        if removed > 0 {
            tracing::info!("removed {removed} stale temp file(s) from {dir:?}");
        }
    }

    let opened = tauri::async_runtime::block_on(async {
        let db = db::Db::open(&db_path).await?;
        // Seed the curated tag vocabulary so well-known tag ids exist for
        // auto-tagging FK integrity and display.
        if let Err(e) = tagging::seed_vocabulary(&db.pool).await {
            tracing::error!("failed to seed tag vocabulary: {e:?}");
        }
        Ok::<_, error::AppError>(db)
    });
    match opened {
        Ok(db) => {
            app.manage(AppState {
                db: Arc::new(Mutex::new(db)),
                thumb_dir,
                decode_dir,
            });
            tracing::info!("database ready at {:?}", db_path);
        }
        Err(e) => {
            tracing::error!("failed to open database: {e:?}");
        }
    }
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "catwalk_lib=debug,info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let app_data_dir = app.path().app_data_dir().expect("app data dir resolvable");
            init_state(app, &app_data_dir);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            can_self_update,
            backup::export_library_backup,
            backup::restore_library_backup,
            libraries::list_libraries,
            libraries::create_library,
            libraries::create_library_dir,
            slicers::detect_slicer_libraries,
            models::list_models,
            models::scan_library,
            models::count_missing_models,
            models::remove_missing_models,
            models::read_model_file,
            models::read_thumbnail,
            models::save_thumbnail,
            models::read_cached_decode,
            models::save_cached_decode,
            models::has_cached_decode,
            models::get_model_metadata,
            tags::list_tags,
            tags::list_model_tags,
            tags::add_model_tag,
            tags::create_and_add_tag,
            tags::bulk_add_tag,
            tags::confirm_model_tag,
            tags::remove_model_tag,
            collections::list_collections,
            collections::create_collection,
            collections::delete_collection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window asks for the library list the moment it loads, so the state
    /// has to exist by the time setup hands control back, not some time after.
    #[test]
    fn state_is_managed_as_soon_as_init_returns() {
        let dir = std::env::temp_dir().join(format!("catwalk-startup-{}", uuid::Uuid::new_v4()));
        let app = tauri::test::mock_app();

        init_state(&app, &dir);

        let state = app
            .try_state::<AppState>()
            .expect("app state should be managed before init_state returns");
        let (libraries, tags): (i64, i64) = tauri::async_runtime::block_on(async {
            let db = state.db.lock().await;
            sqlx::query_as("SELECT (SELECT COUNT(*) FROM libraries), (SELECT COUNT(*) FROM tags)")
                .fetch_one(&db.pool)
                .await
                .unwrap()
        });
        assert_eq!(libraries, 0, "a new profile starts with no libraries");
        assert!(tags > 0, "the tag vocabulary should already be seeded");
        assert!(dir.join("catwalk.db").is_file());
        assert!(state.thumb_dir.is_dir() && state.decode_dir.is_dir());

        tauri::async_runtime::block_on(async { state.db.lock().await.pool.close().await });
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A cache write killed before its rename leaves a temp file that nothing
    /// else would ever delete, so startup clears the old ones.
    #[test]
    fn startup_clears_temp_files_left_by_interrupted_cache_writes() {
        let dir = std::env::temp_dir().join(format!("catwalk-startup-{}", uuid::Uuid::new_v4()));
        let id = uuid::Uuid::new_v4();
        let leftover = |sub: &str, name: &str, age: std::time::Duration| {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            let path = dir.join(sub).join(name);
            std::fs::write(&path, b"partial").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(std::time::SystemTime::now() - age)
                .unwrap();
            path
        };
        let stale_decode = leftover("decodes", &format!(".abc.bin.{id}.tmp"), STALE_TEMP_AGE * 2);
        let stale_thumb = leftover(
            "thumbnails",
            &format!(".abc.png.{id}.tmp"),
            STALE_TEMP_AGE * 2,
        );
        let fresh = leftover(
            "decodes",
            &format!(".def.bin.{id}.tmp"),
            std::time::Duration::ZERO,
        );
        let cached = leftover("decodes", "abc.bin", STALE_TEMP_AGE * 2);
        let app = tauri::test::mock_app();

        init_state(&app, &dir);

        assert!(!stale_decode.exists() && !stale_thumb.exists());
        assert!(fresh.exists(), "a write that may still be running is kept");
        assert!(cached.exists(), "cache entries are never swept");

        let state = app.try_state::<AppState>().unwrap();
        tauri::async_runtime::block_on(async { state.db.lock().await.pool.close().await });
        std::fs::remove_dir_all(&dir).ok();
    }
}
