mod atomic;
mod backup;
mod collections;
mod db;
mod disk;
mod error;
mod libraries;
#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
mod mac_access;
mod models;
mod open_with;
mod parsers;
mod scanner;
mod slicers;
mod startup;
mod store;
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
    if cfg!(debug_assertions) || store::is_store_app() {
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

    let mut builder = tauri::Builder::default();
    if !store::is_store_app() {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    }
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            let data_dir = store::data_dir(
                app.path().app_data_dir().expect("app data dir resolvable"),
                dirs::home_dir().as_deref(),
                store::windows_package(),
            );
            startup::init_state(app, &data_dir);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            can_self_update,
            store::is_store_app,
            startup::startup_problem,
            startup::retry_startup,
            startup::restore_database_copy,
            startup::start_with_empty_database,
            backup::export_library_backup,
            backup::restore_library_backup,
            libraries::list_libraries,
            libraries::create_library,
            libraries::create_library_dir,
            libraries::rename_library,
            libraries::check_library_folder,
            libraries::relocate_library,
            libraries::remove_library,
            slicers::detect_slicer_libraries,
            models::list_models,
            models::scan_library,
            models::count_missing_models,
            models::count_untagged_models,
            models::remove_missing_models,
            models::read_model_file,
            models::read_thumbnail,
            models::save_thumbnail,
            models::read_cached_decode,
            models::save_cached_decode,
            models::has_cached_decode,
            models::get_model_metadata,
            open_with::list_slicers,
            open_with::choose_slicer,
            open_with::open_in_slicer,
            open_with::show_in_folder,
            tags::list_tags,
            tags::list_suggested_tags,
            tags::answer_suggestion,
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
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_, _event| {
            #[cfg(all(target_os = "macos", feature = "mac-app-store"))]
            if matches!(_event, tauri::RunEvent::Exit) {
                mac_access::close_all();
            }
        });
}
