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

use std::path::PathBuf;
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
            let app_data_dir = app
                .path()
                .app_data_dir()
                .expect("app data dir resolvable");
            std::fs::create_dir_all(&app_data_dir).ok();
            let db_path = app_data_dir.join("catwalk.db");
            let thumb_dir = app_data_dir.join("thumbnails");
            std::fs::create_dir_all(&thumb_dir).ok();
            let decode_dir = app_data_dir.join("decodes");
            std::fs::create_dir_all(&decode_dir).ok();

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                match db::Db::open(&db_path).await {
                    Ok(db) => {
                        // Seed the curated tag vocabulary so well-known tag ids
                        // exist for auto-tagging FK integrity and display.
                        if let Err(e) = tagging::seed_vocabulary(&db.pool).await {
                            tracing::error!("failed to seed tag vocabulary: {e:?}");
                        }
                        handle.manage(AppState {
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
            });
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
