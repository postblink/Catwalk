//! Versioned export/import for Catwalk's library index and user curation.
//!
//! Model source files stay in place. Thumbnail/decode caches are intentionally
//! omitted because they are regenerable from the indexed model files.

use crate::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::HashMap;
#[cfg(any(test, not(all(target_os = "macos", feature = "mac-app-store"))))]
use std::io::Write;
use std::path::Path;

pub const BACKUP_VERSION: u32 = 1;
const MAX_BACKUP_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupDocument {
    pub format: String,
    pub version: u32,
    pub libraries: Vec<LibraryRecord>,
    pub models: Vec<ModelRecord>,
    pub metadata: Vec<MetadataRecord>,
    pub tags: Vec<TagRecord>,
    pub model_tags: Vec<ModelTagRecord>,
    pub smart_collections: Vec<CollectionRecord>,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct LibraryRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModelRecord {
    pub id: String,
    pub library_id: String,
    pub relative_path: String,
    pub filename: String,
    pub extension: String,
    pub size_bytes: i64,
    pub byte_hash: Option<String>,
    pub geometry_hash: Option<String>,
    pub source_url: Option<String>,
    pub source_license: Option<String>,
    pub notes: Option<String>,
    pub indexed_at: String,
    pub modified_at: String,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct MetadataRecord {
    pub model_id: String,
    pub format: String,
    pub plate_count: Option<i64>,
    pub print_time_seconds: Option<i64>,
    pub filament_grams: Option<f64>,
    pub filament_types: Option<String>,
    pub nozzle_diameter: Option<f64>,
    pub layer_height: Option<f64>,
    pub bbox_min_x: Option<f64>,
    pub bbox_min_y: Option<f64>,
    pub bbox_min_z: Option<f64>,
    pub bbox_max_x: Option<f64>,
    pub bbox_max_y: Option<f64>,
    pub bbox_max_z: Option<f64>,
    pub triangle_count: Option<i64>,
    pub extra_json: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct TagRecord {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub category: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct ModelTagRecord {
    pub model_id: String,
    pub tag_id: String,
    pub source: String,
    pub confidence: Option<f64>,
    pub confirmed: i64,
    pub created_at: String,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct CollectionRecord {
    pub id: String,
    pub name: String,
    pub query: String,
    pub icon: Option<String>,
    pub created_at: String,
}

impl BackupDocument {
    pub async fn export(pool: &SqlitePool) -> AppResult<Self> {
        let mut tx = pool.begin().await?;
        let doc = Self {
            format: "catwalk-library-backup".into(),
            version: BACKUP_VERSION,
            libraries: sqlx::query_as("SELECT id, name, root_path, created_at, updated_at FROM libraries ORDER BY id")
                .fetch_all(&mut *tx).await?,
            models: sqlx::query_as("SELECT id, library_id, relative_path, filename, extension, size_bytes, byte_hash, geometry_hash, source_url, source_license, notes, indexed_at, modified_at FROM models ORDER BY id")
                .fetch_all(&mut *tx).await?,
            metadata: sqlx::query_as("SELECT model_id, format, plate_count, print_time_seconds, filament_grams, filament_types, nozzle_diameter, layer_height, bbox_min_x, bbox_min_y, bbox_min_z, bbox_max_x, bbox_max_y, bbox_max_z, triangle_count, extra_json FROM model_metadata ORDER BY model_id")
                .fetch_all(&mut *tx).await?,
            tags: sqlx::query_as("SELECT id, name, color, category, created_at FROM tags ORDER BY id")
                .fetch_all(&mut *tx).await?,
            model_tags: sqlx::query_as("SELECT model_id, tag_id, source, confidence, confirmed, created_at FROM model_tags ORDER BY model_id, tag_id")
                .fetch_all(&mut *tx).await?,
            smart_collections: sqlx::query_as("SELECT id, name, query, icon, created_at FROM smart_collections ORDER BY id")
                .fetch_all(&mut *tx).await?,
        };
        tx.commit().await?;
        Ok(doc)
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.format != "catwalk-library-backup" {
            return Err(AppError::InvalidInput("Not a Catwalk backup".into()));
        }
        if self.version != BACKUP_VERSION {
            return Err(AppError::InvalidInput(format!(
                "Unsupported Catwalk backup version {} (this app supports {})",
                self.version, BACKUP_VERSION
            )));
        }
        if self.libraries.len() > 10_000
            || self.models.len() > 2_000_000
            || self.metadata.len() > 2_000_000
            || self.tags.len() > 100_000
            || self.model_tags.len() > 10_000_000
            || self.smart_collections.len() > 100_000
        {
            return Err(AppError::InvalidInput(
                "Backup contains too many records".into(),
            ));
        }
        let library_ids: std::collections::HashSet<_> =
            self.libraries.iter().map(|r| &r.id).collect();
        let model_ids: std::collections::HashSet<_> = self.models.iter().map(|r| &r.id).collect();
        let tag_ids: std::collections::HashSet<_> = self.tags.iter().map(|r| &r.id).collect();
        if library_ids.len() != self.libraries.len()
            || model_ids.len() != self.models.len()
            || tag_ids.len() != self.tags.len()
        {
            return Err(AppError::InvalidInput(
                "Backup contains duplicate record ids".into(),
            ));
        }
        if self
            .models
            .iter()
            .any(|m| !library_ids.contains(&m.library_id))
            || self
                .metadata
                .iter()
                .any(|m| !model_ids.contains(&m.model_id))
            || self
                .model_tags
                .iter()
                .any(|t| !model_ids.contains(&t.model_id) || !tag_ids.contains(&t.tag_id))
        {
            return Err(AppError::InvalidInput(
                "Backup contains broken record references".into(),
            ));
        }
        Ok(())
    }

    pub async fn restore_into_empty(&self, pool: &SqlitePool) -> AppResult<()> {
        self.validate()?;
        let has_records: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM libraries) OR EXISTS(SELECT 1 FROM models) OR EXISTS(SELECT 1 FROM smart_collections)"
        ).fetch_one(pool).await?;
        if has_records {
            return Err(AppError::InvalidInput(
                "Restore requires an empty Catwalk database; existing libraries or collections were found".into()
            ));
        }

        let mut tx = pool.begin().await?;
        let mut tag_ids = HashMap::new();
        for tag in &self.tags {
            let by_name: Option<String> =
                sqlx::query_scalar("SELECT id FROM tags WHERE name = ? COLLATE NOCASE")
                    .bind(&tag.name)
                    .fetch_optional(&mut *tx)
                    .await?;
            let id = if let Some(id) = by_name {
                sqlx::query("UPDATE tags SET color = ?, category = ? WHERE id = ?")
                    .bind(&tag.color)
                    .bind(&tag.category)
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                id
            } else {
                sqlx::query("INSERT INTO tags (id, name, color, category, created_at) VALUES (?, ?, ?, ?, ?)")
                    .bind(&tag.id).bind(&tag.name).bind(&tag.color).bind(&tag.category).bind(&tag.created_at)
                    .execute(&mut *tx).await?;
                tag.id.clone()
            };
            tag_ids.insert(tag.id.as_str(), id);
        }
        for lib in &self.libraries {
            sqlx::query("INSERT INTO libraries (id, name, root_path, created_at, updated_at) VALUES (?, ?, ?, ?, ?)")
                .bind(&lib.id).bind(&lib.name).bind(&lib.root_path).bind(&lib.created_at).bind(&lib.updated_at)
                .execute(&mut *tx).await?;
        }
        for model in &self.models {
            sqlx::query("INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, byte_hash, geometry_hash, source_url, source_license, notes, indexed_at, modified_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(&model.id).bind(&model.library_id).bind(&model.relative_path).bind(&model.filename)
                .bind(&model.extension).bind(model.size_bytes).bind(&model.byte_hash).bind(&model.geometry_hash)
                .bind(&model.source_url).bind(&model.source_license).bind(&model.notes).bind(&model.indexed_at).bind(&model.modified_at)
                .execute(&mut *tx).await?;
        }
        for metadata in &self.metadata {
            sqlx::query("INSERT INTO model_metadata (model_id, format, plate_count, print_time_seconds, filament_grams, filament_types, nozzle_diameter, layer_height, bbox_min_x, bbox_min_y, bbox_min_z, bbox_max_x, bbox_max_y, bbox_max_z, triangle_count, extra_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(&metadata.model_id).bind(&metadata.format).bind(metadata.plate_count).bind(metadata.print_time_seconds)
                .bind(metadata.filament_grams).bind(&metadata.filament_types).bind(metadata.nozzle_diameter).bind(metadata.layer_height)
                .bind(metadata.bbox_min_x).bind(metadata.bbox_min_y).bind(metadata.bbox_min_z).bind(metadata.bbox_max_x)
                .bind(metadata.bbox_max_y).bind(metadata.bbox_max_z).bind(metadata.triangle_count).bind(&metadata.extra_json)
                .execute(&mut *tx).await?;
        }
        for assignment in &self.model_tags {
            let tag_id = tag_ids
                .get(assignment.tag_id.as_str())
                .ok_or_else(|| AppError::InvalidInput("Backup references a missing tag".into()))?;
            sqlx::query("INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed, created_at) VALUES (?, ?, ?, ?, ?, ?)")
                .bind(&assignment.model_id).bind(tag_id).bind(&assignment.source).bind(assignment.confidence)
                .bind(assignment.confirmed).bind(&assignment.created_at).execute(&mut *tx).await?;
        }
        for collection in &self.smart_collections {
            sqlx::query("INSERT INTO smart_collections (id, name, query, icon, created_at) VALUES (?, ?, ?, ?, ?)")
                .bind(&collection.id).bind(&collection.name).bind(&collection.query).bind(&collection.icon)
                .bind(&collection.created_at).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

pub async fn export_to_file(pool: &SqlitePool, path: &Path) -> AppResult<usize> {
    let doc = BackupDocument::export(pool).await?;
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| AppError::Other(e.to_string()))?;
    if bytes.len() as u64 > MAX_BACKUP_BYTES {
        return Err(AppError::InvalidInput(
            "Backup exceeds the 256 MiB limit".into(),
        ));
    }
    atomic_write(path, &bytes)?;
    Ok(doc.libraries.len())
}

pub async fn restore_from_file(pool: &SqlitePool, path: &Path) -> AppResult<usize> {
    let size = std::fs::metadata(path)?.len();
    if size > MAX_BACKUP_BYTES {
        return Err(AppError::InvalidInput(
            "Backup exceeds the 256 MiB limit".into(),
        ));
    }
    let bytes = std::fs::read(path)?;
    let doc: BackupDocument = serde_json::from_slice(&bytes)
        .map_err(|e| AppError::InvalidInput(format!("Invalid backup file: {e}")))?;
    let count = doc.libraries.len();
    doc.restore_into_empty(pool).await?;
    Ok(count)
}

#[cfg(all(target_os = "macos", feature = "mac-app-store"))]
fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    use std::ffi::{c_char, CString};
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        fn cw_save_backup(path: *const c_char, data: *const u8, len: usize) -> i32;
    }
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| AppError::InvalidInput("Invalid backup path".into()))?;
    // SAFETY: Foundation uses both buffers synchronously and retains neither.
    let error = unsafe { cw_save_backup(path.as_ptr(), bytes.as_ptr(), bytes.len()) };
    if error != 0 {
        return Err(std::io::Error::from_raw_os_error(error).into());
    }
    Ok(())
}

#[cfg(not(all(target_os = "macos", feature = "mac-app-store")))]
fn atomic_write(path: &Path, bytes: &[u8]) -> AppResult<()> {
    let parent = path.parent().ok_or_else(|| {
        AppError::InvalidInput("Backup destination needs a parent directory".into())
    })?;
    let name = path
        .file_name()
        .ok_or_else(|| AppError::InvalidInput("Backup destination needs a filename".into()))?;
    let temp = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(&temp);
        return Err(e.into());
    }
    drop(file);
    if let Err(e) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(e.into());
    }
    Ok(())
}

#[tauri::command]
pub async fn export_library_backup(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> AppResult<Option<usize>> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("Catwalk backup", &["json"])
        .set_file_name("Catwalk-backup.json")
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let pool = { state.db.lock().await.pool.clone() };
    export_to_file(&pool, &path).await.map(Some)
}

#[tauri::command]
pub async fn restore_library_backup(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
) -> AppResult<Option<usize>> {
    use tauri_plugin_dialog::DialogExt;
    let Some(path) = app
        .dialog()
        .file()
        .add_filter("Catwalk backup", &["json"])
        .blocking_pick_file()
    else {
        return Ok(None);
    };
    let path = path
        .into_path()
        .map_err(|e| AppError::InvalidInput(e.to_string()))?;
    let pool = { state.db.lock().await.pool.clone() };
    restore_from_file(&pool, &path).await.map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn db() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn round_trip_restores_curated_library_into_fresh_database() {
        let source = db().await;
        crate::tagging::seed_vocabulary(&source).await.unwrap();
        let id = "library-1";
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES (?, ?, ?)")
            .bind(id)
            .bind("Models")
            .bind("/original/models")
            .execute(&source)
            .await
            .unwrap();
        sqlx::query("INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) VALUES ('model-1', ?, 'dragon.3mf', 'dragon.3mf', '3mf', 42, '2026-01-01T00:00:00Z')")
            .bind(id).execute(&source).await.unwrap();
        sqlx::query("INSERT INTO model_metadata (model_id, format, print_time_seconds, extra_json) VALUES ('model-1', '3mf-bambu', 3600, '{\"version\":1}')")
            .execute(&source).await.unwrap();
        sqlx::query("INSERT INTO tags (id, name, color, category) VALUES ('custom-tag', 'Personal Dragon', '#ff00aa', 'subject')")
            .execute(&source).await.unwrap();
        sqlx::query("INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed) VALUES ('model-1', 'custom-tag', 'manual', 1.0, 1)")
            .execute(&source).await.unwrap();
        sqlx::query("INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed) VALUES ('model-1', 'material-pla', 'auto-tier1', 1.0, 0)")
            .execute(&source).await.unwrap();
        sqlx::query("INSERT INTO smart_collections (id, name, query, icon) VALUES ('collection-1', 'Big dragons', '{\"q\":\"dragon\"}', 'bookmark')")
            .execute(&source).await.unwrap();

        let backup_path = std::env::temp_dir().join(format!(
            "catwalk-backup-roundtrip-{}-{}.json",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let count = export_to_file(&source, &backup_path).await.unwrap();
        assert_eq!(count, 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&backup_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let target = db().await;
        crate::tagging::seed_vocabulary(&target).await.unwrap();
        assert_eq!(restore_from_file(&target, &backup_path).await.unwrap(), 1);
        std::fs::remove_file(&backup_path).unwrap();

        let data: (String, String, i64) = sqlx::query_as("SELECT l.name, m.relative_path, md.print_time_seconds FROM libraries l JOIN models m ON m.library_id = l.id JOIN model_metadata md ON md.model_id = m.id")
            .fetch_one(&target).await.unwrap();
        assert_eq!(data, ("Models".into(), "dragon.3mf".into(), 3600));
        let tag_name: String = sqlx::query_scalar("SELECT name FROM tags WHERE id = (SELECT tag_id FROM model_tags WHERE model_id = 'model-1' AND source = 'manual')")
            .fetch_one(&target).await.unwrap();
        assert_eq!(tag_name, "Personal Dragon");
        let canonical_tag: String = sqlx::query_scalar(
            "SELECT tag_id FROM model_tags WHERE model_id = 'model-1' AND source = 'auto-tier1'",
        )
        .fetch_one(&target)
        .await
        .unwrap();
        assert_eq!(canonical_tag, "material-pla");
        let collections: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM smart_collections WHERE id = 'collection-1'")
                .fetch_one(&target)
                .await
                .unwrap();
        assert_eq!(collections, 1);
    }

    #[tokio::test]
    async fn restore_rejects_existing_data_without_mutating_it() {
        let target = db().await;
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('existing', 'Keep me', '/existing')")
            .execute(&target).await.unwrap();
        let empty_source = db().await;
        let backup = BackupDocument::export(&empty_source).await.unwrap();
        assert!(backup.restore_into_empty(&target).await.is_err());
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM libraries WHERE id = 'existing'")
            .fetch_one(&target)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn failed_restore_rolls_back_partial_writes() {
        let source = db().await;
        let mut backup = BackupDocument::export(&source).await.unwrap();
        backup.tags.push(TagRecord {
            id: "a-valid-tag".into(),
            name: "Temporary tag".into(),
            color: None,
            category: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        });
        backup.tags.push(TagRecord {
            id: "material-pla".into(),
            name: "Conflicting custom tag".into(),
            color: None,
            category: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        });
        let target = db().await;
        crate::tagging::seed_vocabulary(&target).await.unwrap();
        assert!(backup.restore_into_empty(&target).await.is_err());
        let libraries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM libraries")
            .fetch_one(&target)
            .await
            .unwrap();
        let temporary_tag: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE name = 'Temporary tag'")
                .fetch_one(&target)
                .await
                .unwrap();
        let bad_tag: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE name = 'Conflicting custom tag'")
                .fetch_one(&target)
                .await
                .unwrap();
        assert_eq!(libraries, 0);
        assert_eq!(temporary_tag, 0);
        assert_eq!(bad_tag, 0);
    }

    #[tokio::test]
    async fn rejects_unsupported_version_and_broken_references() {
        let pool = db().await;
        let mut backup = BackupDocument::export(&pool).await.unwrap();
        backup.version += 1;
        assert!(backup.validate().is_err());
        backup.version = BACKUP_VERSION;
        backup.models.push(ModelRecord {
            id: "orphan".into(),
            library_id: "missing".into(),
            relative_path: "x.obj".into(),
            filename: "x.obj".into(),
            extension: "obj".into(),
            size_bytes: 1,
            byte_hash: None,
            geometry_hash: None,
            source_url: None,
            source_license: None,
            notes: None,
            indexed_at: "now".into(),
            modified_at: "now".into(),
        });
        assert!(backup.validate().is_err());
    }

    /// A restored 3MF keeps its size and mtime, so the scanner sees it as
    /// unchanged. Its embedded preview still has to come back on the next scan,
    /// because the thumbnail cache is not part of a backup.
    #[tokio::test]
    async fn restored_3mf_gets_its_preview_back_on_next_scan() {
        use zip::write::SimpleFileOptions;

        let root =
            std::env::temp_dir().join(format!("catwalk-backup-3mf-{}", uuid::Uuid::new_v4()));
        let thumbs_a = root.join(".thumbs-a");
        let thumbs_b = root.join(".thumbs-b");
        std::fs::create_dir_all(&thumbs_a).unwrap();
        std::fs::create_dir_all(&thumbs_b).unwrap();

        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&64u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let model = br#"<?xml version="1.0"?><model unit="millimeter"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
        let file = std::fs::File::create(root.join("dragon.3mf")).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("3D/3dmodel.model", opts).unwrap();
        zw.write_all(model).unwrap();
        zw.start_file("Metadata/plate_1.png", opts).unwrap();
        zw.write_all(&png).unwrap();
        zw.finish().unwrap();

        let source = db().await;
        crate::tagging::seed_vocabulary(&source).await.unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('lib', 'Models', ?)")
            .bind(root.to_string_lossy().to_string())
            .execute(&source)
            .await
            .unwrap();
        crate::scanner::index::scan_library(&source, "lib", &thumbs_a, |_| {})
            .await
            .unwrap();
        let before: Option<String> = sqlx::query_scalar("SELECT thumbnail_path FROM models")
            .fetch_one(&source)
            .await
            .unwrap();
        assert!(
            before.is_some(),
            "the first scan should extract the preview"
        );

        let backup = BackupDocument::export(&source).await.unwrap();
        let target = db().await;
        crate::tagging::seed_vocabulary(&target).await.unwrap();
        backup.restore_into_empty(&target).await.unwrap();
        crate::scanner::index::scan_library(&target, "lib", &thumbs_b, |_| {})
            .await
            .unwrap();
        let after: Option<String> = sqlx::query_scalar("SELECT thumbnail_path FROM models")
            .fetch_one(&target)
            .await
            .unwrap();
        std::fs::remove_dir_all(&root).ok();
        assert!(
            after.is_some(),
            "the scan after a restore should rebuild the preview"
        );
    }
}
