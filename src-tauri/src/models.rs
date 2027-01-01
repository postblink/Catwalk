use crate::disk;
use crate::error::AppResult;
use crate::scanner::{self, ScanProgress, ScanResult};
use crate::AppState;
use serde::Serialize;
use tauri::{Emitter, State};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ModelRow {
    pub id: String,
    pub library_id: String,
    pub relative_path: String,
    pub filename: String,
    pub extension: String,
    pub size_bytes: i64,
    pub byte_hash: Option<String>,
    pub thumbnail_path: Option<String>,
    pub modified_at: String,
    pub indexed_at: String,
    /// Set while the file isn't where the last scan expected it.
    pub missing_since: Option<String>,
}

/// Parsed slicer/format metadata for a single model.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ModelMetadata {
    pub model_id: String,
    pub format: String,
    pub plate_count: Option<i64>,
    pub print_time_seconds: Option<i64>,
    pub filament_grams: Option<f64>,
    pub filament_types: Option<String>, // JSON array string
    pub nozzle_diameter: Option<f64>,
    pub layer_height: Option<f64>,
    pub bbox_min_x: Option<f64>,
    pub bbox_min_y: Option<f64>,
    pub bbox_min_z: Option<f64>,
    pub bbox_max_x: Option<f64>,
    pub bbox_max_y: Option<f64>,
    pub bbox_max_z: Option<f64>,
    pub triangle_count: Option<i64>,
}

/// Fetch parsed metadata for a model, if any was extracted during scanning.
#[tauri::command]
pub async fn get_model_metadata(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<Option<ModelMetadata>> {
    let db = state.db.lock().await;
    let row = sqlx::query_as::<_, ModelMetadata>(
        "SELECT model_id, format, plate_count, print_time_seconds, filament_grams, \
         filament_types, nozzle_diameter, layer_height, bbox_min_x, bbox_min_y, \
         bbox_min_z, bbox_max_x, bbox_max_y, bbox_max_z, triangle_count \
         FROM model_metadata WHERE model_id = ?",
    )
    .bind(&model_id)
    .fetch_optional(&db.pool)
    .await?;
    Ok(row)
}

/// List models in a library, optionally filtered by a tag (or by having none)
/// and/or a free-text query (case-insensitive substring of the filename or
/// relative path), ordered by filename. With `suggested`, the tag filter finds
/// the models it was only suggested for.
#[tauri::command]
pub async fn list_models(
    state: State<'_, AppState>,
    library_id: String,
    tag_id: Option<String>,
    suggested: Option<bool>,
    untagged: Option<bool>,
    query: Option<String>,
) -> AppResult<Vec<ModelRow>> {
    let db = state.db.lock().await;
    let tag = tag_id
        .as_deref()
        .map(|id| (id, !suggested.unwrap_or(false)));
    let untagged = untagged.unwrap_or(false);
    list_models_in(&db.pool, &library_id, tag, untagged, query).await
}

async fn list_models_in(
    pool: &sqlx::SqlitePool,
    library_id: &str,
    // The tag's id, and whether it has to be accepted or only suggested.
    tag: Option<(&str, bool)>,
    untagged: bool,
    query: Option<String>,
) -> AppResult<Vec<ModelRow>> {
    // Turn a non-empty query into a LIKE pattern, escaping the LIKE wildcards so a
    // literal `%` or `_` in the search text matches itself.
    let like = query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| {
            let escaped = q
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{escaped}%")
        });

    // The `IS NULL` guards keep the filtered and unfiltered paths on one prepared
    // statement. LIKE is case-insensitive for ASCII in SQLite by default.
    let rows = sqlx::query_as::<_, ModelRow>(
        "SELECT m.id, m.library_id, m.relative_path, m.filename, m.extension, \
         m.size_bytes, m.byte_hash, m.thumbnail_path, m.modified_at, m.indexed_at, \
         m.missing_since \
         FROM models m \
         WHERE m.library_id = ?1 \
         AND (?2 IS NULL OR EXISTS ( \
             SELECT 1 FROM model_tags mt WHERE mt.model_id = m.id AND mt.tag_id = ?2 \
             AND mt.confirmed = ?5 \
         )) \
         AND (?3 IS NULL OR m.filename LIKE ?3 ESCAPE '\\' \
              OR m.relative_path LIKE ?3 ESCAPE '\\') \
         AND (NOT ?4 OR NOT EXISTS ( \
             SELECT 1 FROM model_tags mt WHERE mt.model_id = m.id AND mt.confirmed = 1 \
         )) \
         ORDER BY m.filename COLLATE NOCASE ASC",
    )
    .bind(library_id)
    .bind(tag.map(|(id, _)| id))
    .bind(&like)
    .bind(untagged)
    .bind(tag.is_none_or(|(_, accepted)| accepted))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// How many of a library's models have no tags. Suggestions don't count.
#[tauri::command]
pub async fn count_untagged_models(
    state: State<'_, AppState>,
    library_id: String,
) -> AppResult<i64> {
    let db = state.db.lock().await;
    count_untagged_in(&db.pool, &library_id).await
}

async fn count_untagged_in(pool: &sqlx::SqlitePool, library_id: &str) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM models m WHERE m.library_id = ? \
         AND NOT EXISTS ( \
             SELECT 1 FROM model_tags mt WHERE mt.model_id = m.id AND mt.confirmed = 1)",
    )
    .bind(library_id)
    .fetch_one(pool)
    .await?)
}

/// Maximum file size we'll stream to the frontend viewer (256 MiB).
const MAX_VIEWER_BYTES: u64 = 256 * 1024 * 1024;

/// Where a model's file is right now. `NotFound` if it isn't there.
///
/// Resolves `model_id` → `(library root, relative_path)` and checks that the
/// real location stays within the library root, which blocks path-traversal via
/// a poisoned `relative_path`. The path returned is the everyday one: on Windows
/// the canonical form starts with `\\\\?\\`, which many apps can't open.
pub(crate) async fn model_file(
    pool: &sqlx::SqlitePool,
    model_id: &str,
) -> AppResult<std::path::PathBuf> {
    let (root, relative_path): (String, String) = sqlx::query_as(
        "SELECT l.root_path, m.relative_path FROM models m \
         JOIN libraries l ON l.id = m.library_id WHERE m.id = ?",
    )
    .bind(model_id)
    .fetch_optional(pool)
    .await?
    .ok_or(crate::error::AppError::NotFound)?;

    let root = std::path::PathBuf::from(root);
    disk::require(&root).await?;
    disk::in_background(move || {
        // Rebuilt piece by piece so Windows gets its own separators throughout.
        let file: std::path::PathBuf = root.join(&relative_path).components().collect();
        let not_found = |_| crate::error::AppError::NotFound;
        let real_root = root.canonicalize().map_err(not_found)?;
        let real_file = file.canonicalize().map_err(not_found)?;
        if !real_file.starts_with(&real_root) {
            return Err(crate::error::AppError::InvalidInput(
                "Resolved path escapes the library root".into(),
            ));
        }
        Ok(file)
    })
    .await
}

/// Read a model file's raw bytes for the frontend 3D loader.
#[tauri::command]
pub async fn read_model_file(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<tauri::ipc::Response> {
    let pool = state.db.lock().await.pool.clone();
    let file = model_file(&pool, &model_id).await?;

    let bytes = disk::in_background(move || {
        let meta = std::fs::metadata(&file)?;
        if meta.len() > MAX_VIEWER_BYTES {
            return Err(crate::error::AppError::InvalidInput(format!(
                "File too large to preview ({} MiB)",
                meta.len() / (1024 * 1024)
            )));
        }
        Ok(std::fs::read(&file)?)
    })
    .await?;
    // Return raw bytes (ArrayBuffer on the JS side) rather than a JSON number[],
    // which would inflate the payload ~4x and cost a parse on a multi-MB mesh.
    Ok(tauri::ipc::Response::new(bytes))
}

/// Trigger a scan of a library. Progress is streamed to the frontend via the
/// `scan:progress` event; the final `ScanResult` is returned directly.
#[tauri::command]
pub async fn scan_library(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    library_id: String,
) -> AppResult<ScanResult> {
    // Clone the pool so we don't hold the state lock across the whole scan.
    let pool = {
        let db = state.db.lock().await;
        db.pool.clone()
    };

    let thumb_dir = state.thumb_dir.clone();
    disk::in_background_async(move || async move {
        scanner::scan_library(&pool, &library_id, &thumb_dir, move |p: ScanProgress| {
            let _ = app.emit("scan:progress", &p);
        })
        .await
    })
    .await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct MissingCount {
    pub missing: i64,
    pub total: i64,
}

/// How many of a library's models had no file at the last scan.
#[tauri::command]
pub async fn count_missing_models(
    state: State<'_, AppState>,
    library_id: String,
) -> AppResult<MissingCount> {
    let pool = state.db.lock().await.pool.clone();
    let count = sqlx::query_as(
        "SELECT COUNT(missing_since) AS missing, COUNT(*) AS total \
         FROM models WHERE library_id = ?",
    )
    .bind(&library_id)
    .fetch_one(&pool)
    .await?;
    Ok(count)
}

/// Remove a library's missing models, and their tags, at the user's request.
#[tauri::command]
pub async fn remove_missing_models(
    state: State<'_, AppState>,
    library_id: String,
) -> AppResult<usize> {
    let pool = state.db.lock().await.pool.clone();
    disk::in_background_async(
        move || async move { scanner::remove_missing(&pool, &library_id).await },
    )
    .await
}

/// Read a cached thumbnail's PNG bytes for a model. Returns `NotFound` if the
/// model has no thumbnail. The stored path is validated against the thumbnail
/// cache dir to prevent reading arbitrary files.
#[tauri::command]
pub async fn read_thumbnail(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<tauri::ipc::Response> {
    let thumb_path: Option<String> = {
        let db = state.db.lock().await;
        sqlx::query_scalar("SELECT thumbnail_path FROM models WHERE id = ?")
            .bind(&model_id)
            .fetch_optional(&db.pool)
            .await?
            .flatten()
    };

    let thumb_path = thumb_path.ok_or(crate::error::AppError::NotFound)?;

    // Confine reads to the thumbnail cache directory.
    let cache_canon = state
        .thumb_dir
        .canonicalize()
        .map_err(|_| crate::error::AppError::NotFound)?;
    let target_canon = std::path::Path::new(&thumb_path)
        .canonicalize()
        .map_err(|_| crate::error::AppError::NotFound)?;
    if !target_canon.starts_with(&cache_canon) {
        return Err(crate::error::AppError::InvalidInput(
            "Thumbnail path escapes the cache directory".into(),
        ));
    }

    Ok(tauri::ipc::Response::new(std::fs::read(&target_canon)?))
}

/// Persist a thumbnail rendered on the frontend (STL/OBJ meshes have no embedded
/// preview, so the WebGL viewer renders one offscreen and hands it back here).
///
/// The image is cached content-addressed by the model's byte hash so identical
/// files share one file, mirroring the 3MF thumbnail path.
#[tauri::command]
pub async fn save_thumbnail(
    state: State<'_, AppState>,
    model_id: String,
    png: Vec<u8>,
) -> AppResult<()> {
    // Reject anything that isn't a PNG before it touches the cache.
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if png.len() < 8 || png[..8] != PNG_SIG {
        return Err(crate::error::AppError::InvalidInput(
            "Thumbnail is not a PNG".into(),
        ));
    }

    let (exists, byte_hash): (bool, Option<String>) = {
        let db = state.db.lock().await;
        let row: Option<Option<String>> =
            sqlx::query_scalar("SELECT byte_hash FROM models WHERE id = ?")
                .bind(&model_id)
                .fetch_optional(&db.pool)
                .await?;
        match row {
            Some(h) => (true, h),
            None => (false, None),
        }
    };
    if !exists {
        return Err(crate::error::AppError::NotFound);
    }

    // Key by byte hash when available; fall back to the model id. Both are
    // already safe (hex / UUID), but sanitize to hex+dash as defense-in-depth so
    // a poisoned value can never escape the cache dir via path separators.
    let raw_key = byte_hash.unwrap_or_else(|| model_id.clone());
    let key: String = raw_key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if key.is_empty() {
        return Err(crate::error::AppError::InvalidInput(
            "Unusable thumbnail cache key".into(),
        ));
    }
    let dest = state.thumb_dir.join(format!("{key}.png"));
    crate::atomic::write_atomic(&dest, &png)?;

    let dest_str = dest.to_string_lossy().into_owned();
    {
        let db = state.db.lock().await;
        sqlx::query("UPDATE models SET thumbnail_path = ? WHERE id = ?")
            .bind(&dest_str)
            .bind(&model_id)
            .execute(&db.pool)
            .await?;
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Decoded-geometry cache
//
// The frontend worker parses a model into plain mesh buffers (positions /
// normals / colors / index), serializes them to a compact `CWD1` or `CWD2` blob, and
// hands it here to persist. On a later load the blob is read back and wrapped in
// THREE objects directly, skipping the file read + parse entirely. Like
// thumbnails, entries are content-addressed by the model's byte hash so
// identical files share one cache file and a changed file misses naturally.
// ---------------------------------------------------------------------------

/// CWD2 adds per-mesh plate IDs for 3MF. Plain meshes still use CWD1.
fn valid_decode_header(data: &[u8]) -> bool {
    data.starts_with(b"CWD1") || data.starts_with(b"CWD2")
}

/// Resolve a model id to its sanitized, content-addressed cache key. Prefers the
/// byte hash (so identical files share an entry); falls back to the model id.
/// Both are already safe (hex / UUID), but we filter to `[A-Za-z0-9-]` as
/// defense-in-depth so a poisoned value can never escape the cache dir.
async fn decode_cache_key(state: &AppState, model_id: &str) -> AppResult<String> {
    // `fetch_optional` of a nullable column gives `Option<Option<String>>`:
    //   None        -> no such model (NotFound)
    //   Some(None)  -> model exists, no hash yet -> fall back to the model id
    //   Some(Some)  -> use the byte hash
    let row: Option<Option<String>> = {
        let db = state.db.lock().await;
        sqlx::query_scalar("SELECT byte_hash FROM models WHERE id = ?")
            .bind(model_id)
            .fetch_optional(&db.pool)
            .await?
    };
    let raw_key = row
        .ok_or(crate::error::AppError::NotFound)?
        .unwrap_or_else(|| model_id.to_string());
    sanitize_key(&raw_key)
}

/// Filter a cache key to `[A-Za-z0-9-]`, erroring if nothing usable remains.
fn sanitize_key(raw: &str) -> AppResult<String> {
    let key: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if key.is_empty() {
        return Err(crate::error::AppError::InvalidInput(
            "Unusable decode cache key".into(),
        ));
    }
    Ok(key)
}

/// Read a model's cached decode blob, or `NotFound` if none is cached yet.
#[tauri::command]
pub async fn read_cached_decode(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<tauri::ipc::Response> {
    let key = decode_cache_key(&state, &model_id).await?;
    let path = state.decode_dir.join(format!("{key}.bin"));
    if !path.exists() {
        return Err(crate::error::AppError::NotFound);
    }
    // Confine reads to the decode cache directory.
    let cache_canon = state
        .decode_dir
        .canonicalize()
        .map_err(|_| crate::error::AppError::NotFound)?;
    let target_canon = path
        .canonicalize()
        .map_err(|_| crate::error::AppError::NotFound)?;
    if !target_canon.starts_with(&cache_canon) {
        return Err(crate::error::AppError::InvalidInput(
            "Decode path escapes the cache directory".into(),
        ));
    }
    Ok(tauri::ipc::Response::new(std::fs::read(&target_canon)?))
}

/// Report whether a model already has a cached decode (cheap stat, no read).
/// Used by the background warmer to skip already-decoded models.
#[tauri::command]
pub async fn has_cached_decode(state: State<'_, AppState>, model_id: String) -> AppResult<bool> {
    let key = decode_cache_key(&state, &model_id).await?;
    Ok(state.decode_dir.join(format!("{key}.bin")).is_file())
}

/// Persist a decode blob produced by the frontend worker. Check the format
/// marker here; the frontend validates the full layout on read.
#[tauri::command]
pub async fn save_cached_decode(
    state: State<'_, AppState>,
    model_id: String,
    data: Vec<u8>,
) -> AppResult<()> {
    if !valid_decode_header(&data) {
        return Err(crate::error::AppError::InvalidInput(
            "Decode blob has a bad magic header".into(),
        ));
    }
    let key = decode_cache_key(&state, &model_id).await?;
    let dest = state.decode_dir.join(format!("{key}.bin"));
    crate::atomic::write_atomic(&dest, &data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn untagged_models_can_be_listed_and_counted() {
        let pool = crate::db::memory_pool().await;
        for lib in ["lib", "other"] {
            sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES (?1, ?1, '/' || ?1)")
                .bind(lib)
                .execute(&pool)
                .await
                .unwrap();
        }
        for (id, lib) in [
            ("bare", "lib"),
            ("bare too", "lib"),
            ("tagged", "lib"),
            ("suggested", "lib"),
            ("elsewhere", "other"),
        ] {
            sqlx::query(
                "INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) \
                 VALUES (?1, ?2, ?1, ?1, 'stl', 1, 'now')",
            )
            .bind(id)
            .bind(lib)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::query("INSERT INTO tags (id, name) VALUES ('t', 't')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id, confirmed) \
             VALUES ('tagged', 't', 1), ('suggested', 't', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let names = |rows: Vec<ModelRow>| -> Vec<String> {
            rows.into_iter().map(|row| row.filename).collect()
        };
        let untagged = list_models_in(&pool, "lib", None, true, None)
            .await
            .unwrap();
        assert_eq!(names(untagged), ["bare", "bare too", "suggested"]);
        let searched = list_models_in(&pool, "lib", None, true, Some("too".into())).await;
        assert_eq!(names(searched.unwrap()), ["bare too"]);
        let all = list_models_in(&pool, "lib", None, false, None)
            .await
            .unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(count_untagged_in(&pool, "lib").await.unwrap(), 3);

        for (accepted, expected) in [(true, "tagged"), (false, "suggested")] {
            let found = list_models_in(&pool, "lib", Some(("t", accepted)), false, None).await;
            assert_eq!(names(found.unwrap()), [expected]);
        }
    }

    #[tokio::test]
    async fn a_model_file_is_found_only_inside_its_library() {
        let pool = crate::db::memory_pool().await;
        let top = std::env::temp_dir().join(format!("catwalk-file-{}", uuid::Uuid::new_v4()));
        let root = top.join("library");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("in.stl"), "x").unwrap();
        std::fs::write(top.join("out.stl"), "x").unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('lib', 'lib', ?)")
            .bind(root.to_string_lossy().as_ref())
            .execute(&pool)
            .await
            .unwrap();
        for path in ["sub/in.stl", "../out.stl", "gone.stl"] {
            sqlx::query(
                "INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) \
                 VALUES (?1, 'lib', ?1, ?1, 'stl', 1, 'now')",
            )
            .bind(path)
            .execute(&pool)
            .await
            .unwrap();
        }
        use crate::error::AppError::{InvalidInput, NotFound};
        let found = model_file(&pool, "sub/in.stl").await.unwrap();
        assert_eq!(found, root.join("sub").join("in.stl"));
        assert!(!found.to_string_lossy().contains("?"));
        let outside = model_file(&pool, "../out.stl").await;
        assert!(matches!(outside, Err(InvalidInput(_))));
        assert!(matches!(model_file(&pool, "gone.stl").await, Err(NotFound)));
        assert!(matches!(model_file(&pool, "nobody").await, Err(NotFound)));
        std::fs::remove_dir_all(&top).ok();
    }
}
