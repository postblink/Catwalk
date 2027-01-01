use super::format::ModelFormat;
use super::hash::hash_file;
use super::walk::{walk_library, DiscoveredFile};
use crate::disk::{self, Folder};
use crate::error::{AppError, AppResult};
use crate::parsers::threemf;
use crate::tagging;
use serde::Serialize;
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

/// Progress payload emitted to the frontend during a scan.
#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub library_id: String,
    pub phase: String, // "walking" | "indexing" | "checking" | "done"
    pub processed: usize,
    pub total: usize,
    pub current: Option<String>,
}

/// Summary returned when a scan finishes.
#[derive(Debug, Clone, Serialize)]
pub struct ScanResult {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    /// Files recognized at a new path, with their tags kept.
    pub moved: usize,
    /// Models with no file at the moment. They stay in the library.
    pub missing: usize,
    pub total_seen: usize,
    /// Files or folders the walk could not read.
    pub unreadable: usize,
}

/// Raise this when the 3MF reader starts reporting something it got wrong or
/// left out before. The next scan then re-reads files it would otherwise skip.
const DETAILS_VERSION: i64 = 2;

/// Existing row state we need to decide whether a file changed.
#[derive(sqlx::FromRow)]
struct ExistingRow {
    id: String,
    size_bytes: i64,
    modified_at: String,
    byte_hash: Option<String>,
    thumbnail_path: Option<String>,
    details_version: i64,
}

/// Run a full scan of one library. `on_progress` is invoked as work proceeds so the
/// caller can forward it to the UI (Tauri events).
pub async fn scan_library<F>(
    pool: &SqlitePool,
    library_id: &str,
    thumb_dir: &Path,
    mut on_progress: F,
) -> AppResult<ScanResult>
where
    F: FnMut(ScanProgress),
{
    let root: String = sqlx::query_scalar("SELECT root_path FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)?;

    let root_path = Path::new(&root);
    match disk::check_library(library_id.to_owned(), root_path).await {
        Folder::Ready => {}
        Folder::Denied => return Err(disk::denied(root_path)),
        Folder::Silent => return Err(disk::silent(root_path)),
        Folder::Gone => {
            return Err(AppError::InvalidInput(format!(
                "Library root no longer exists: {root}"
            )))
        }
    }

    on_progress(ScanProgress {
        library_id: library_id.to_string(),
        phase: "walking".into(),
        processed: 0,
        total: 0,
        current: None,
    });

    let walk = walk_library(root_path)?;
    let unreadable = walk.unreadable;
    let discovered = walk.files;
    let total = discovered.len();

    let mut result = ScanResult {
        added: 0,
        updated: 0,
        unchanged: 0,
        moved: 0,
        missing: 0,
        total_seen: total,
        unreadable,
    };

    let seen_paths: HashSet<String> = discovered
        .iter()
        .map(|file| file.relative_path.clone())
        .collect();

    // Before indexing, so a moved file updates its old row instead of being
    // added as a new, untagged model.
    result.moved =
        follow_moved_files(pool, library_id, root_path, &discovered, &seen_paths).await?;

    for (i, file) in discovered.iter().enumerate() {
        on_progress(ScanProgress {
            library_id: library_id.to_string(),
            phase: "indexing".into(),
            processed: i,
            total,
            current: Some(file.filename.clone()),
        });

        match upsert_file(pool, library_id, file, thumb_dir).await {
            Ok(Upsert::Added) => result.added += 1,
            Ok(Upsert::Updated) => result.updated += 1,
            Ok(Upsert::Unchanged) => result.unchanged += 1,
            Err(e) => tracing::warn!("failed to index {}: {e:?}", file.relative_path),
        }
    }

    on_progress(ScanProgress {
        library_id: library_id.to_string(),
        phase: "checking".into(),
        processed: total,
        total,
        current: None,
    });
    result.missing = update_missing(pool, library_id, root_path, &seen_paths).await?;

    on_progress(ScanProgress {
        library_id: library_id.to_string(),
        phase: "done".into(),
        processed: total,
        total,
        current: None,
    });

    Ok(result)
}

/// An unchanged 3MF can still be missing its preview: the thumbnail cache is
/// not part of a backup, so a restored index points at nothing. Pull the
/// embedded PNG back out without re-hashing or re-parsing the model. Best
/// effort — a file with no embedded preview just stays on the placeholder.
async fn restore_missing_thumbnail(
    pool: &SqlitePool,
    row: &ExistingRow,
    file: &DiscoveredFile,
    thumb_dir: &Path,
) {
    if row.thumbnail_path.is_some() || !matches!(file.format, ModelFormat::ThreeMf) {
        return;
    }
    let Some(byte_hash) = row.byte_hash.as_deref() else {
        return;
    };
    let dest = thumb_dir.join(format!("{byte_hash}.png"));
    if !dest.exists() {
        match threemf::read_thumbnail(&file.absolute_path) {
            Ok(Some(png)) => {
                if let Err(e) = crate::atomic::write_atomic(&dest, &png) {
                    tracing::warn!("failed to cache thumbnail for {}: {e}", file.filename);
                    return;
                }
            }
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("failed to read thumbnail from {}: {e}", file.filename);
                return;
            }
        }
    }
    if let Err(e) = sqlx::query("UPDATE models SET thumbnail_path = ? WHERE id = ?")
        .bind(dest.to_string_lossy().into_owned())
        .bind(&row.id)
        .execute(pool)
        .await
    {
        tracing::warn!("failed to record thumbnail for {}: {e}", file.filename);
    }
}

enum Upsert {
    Added,
    Updated,
    Unchanged,
}

async fn upsert_file(
    pool: &SqlitePool,
    library_id: &str,
    file: &DiscoveredFile,
    thumb_dir: &Path,
) -> AppResult<Upsert> {
    let existing: Option<ExistingRow> = sqlx::query_as(
        "SELECT id, size_bytes, modified_at, byte_hash, thumbnail_path, details_version \
         FROM models \
         WHERE library_id = ? AND relative_path = ?",
    )
    .bind(library_id)
    .bind(&file.relative_path)
    .fetch_optional(pool)
    .await?;

    let modified_rfc = file.modified.to_rfc3339();
    let size = file.size_bytes as i64;

    if let Some(row) = &existing {
        // Unchanged if size and mtime match — skip the expensive hash.
        if row.size_bytes == size && row.modified_at == modified_rfc {
            refresh_old_details(pool, row, file, thumb_dir).await;
            restore_missing_thumbnail(pool, row, file, thumb_dir).await;
            return Ok(Upsert::Unchanged);
        }
    }

    // File is new or changed: compute byte hash.
    let byte_hash = hash_file(&file.absolute_path)?;

    // Same contents with a new date, such as a library copied to another drive.
    // Nothing to re-read, and re-tagging would bring back dismissed suggestions.
    if let Some(row) = &existing {
        if row.byte_hash.as_deref() == Some(byte_hash.as_str()) {
            sqlx::query("UPDATE models SET modified_at = ? WHERE id = ?")
                .bind(&modified_rfc)
                .bind(&row.id)
                .execute(pool)
                .await?;
            refresh_old_details(pool, row, file, thumb_dir).await;
            restore_missing_thumbnail(pool, row, file, thumb_dir).await;
            return Ok(Upsert::Unchanged);
        }
    }

    let (model_id, outcome) = if let Some(row) = existing {
        // Previews are cached under the old contents' hash, so forget the old
        // picture: a 3MF gets its new embedded preview just below, and the grid
        // renders a fresh one for STL/OBJ.
        sqlx::query(
            "UPDATE models SET filename = ?, extension = ?, size_bytes = ?, \
             thumbnail_path = NULL, byte_hash = ?, modified_at = ?, indexed_at = datetime('now') WHERE id = ?",
        )
        .bind(&file.filename)
        .bind(&file.extension)
        .bind(size)
        .bind(&byte_hash)
        .bind(&modified_rfc)
        .bind(&row.id)
        .execute(pool)
        .await?;
        (row.id, Upsert::Updated)
    } else {
        let id = Uuid::new_v4().to_string();
        // ON CONFLICT guards against a concurrent scan having inserted the same
        // (library_id, relative_path) between our SELECT and this INSERT. We then
        // read the canonical id back so it's correct whether we inserted or the
        // conflicting row won.
        sqlx::query(
            "INSERT INTO models (id, library_id, relative_path, filename, extension, \
             size_bytes, byte_hash, modified_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(library_id, relative_path) DO UPDATE SET \
             filename = excluded.filename, extension = excluded.extension, \
             size_bytes = excluded.size_bytes, byte_hash = excluded.byte_hash, \
             modified_at = excluded.modified_at, indexed_at = datetime('now')",
        )
        .bind(&id)
        .bind(library_id)
        .bind(&file.relative_path)
        .bind(&file.filename)
        .bind(&file.extension)
        .bind(size)
        .bind(&byte_hash)
        .bind(&modified_rfc)
        .execute(pool)
        .await?;

        let canonical_id: String =
            sqlx::query_scalar("SELECT id FROM models WHERE library_id = ? AND relative_path = ?")
                .bind(library_id)
                .bind(&file.relative_path)
                .fetch_one(pool)
                .await?;
        (canonical_id, Upsert::Added)
    };

    // Extract metadata + a preview thumbnail for formats that carry them. Failures
    // here are non-fatal: the file is still indexed, just without rich metadata.
    // The parsed 3MF data (if any) also feeds tier-1 auto-tagging below.
    let threemf_data = if file.format == ModelFormat::ThreeMf {
        read_threemf_details(pool, &model_id, file, &byte_hash, thumb_dir).await
    } else {
        None
    };

    // Deterministic auto-tagging. Tier-1 draws on parsed metadata (3MF only);
    // tier-2 always runs against the filename. Non-fatal on failure.
    let input = tagging::AutoTagInput {
        filename: &file.filename,
        format: threemf_data.as_ref().map(|d| d.format.as_str()),
        filament_types: threemf_data
            .as_ref()
            .map(|d| d.filament_types.as_slice())
            .unwrap_or(&[]),
        bbox: threemf_data.as_ref().and_then(|d| d.bbox),
        triangle_count: threemf_data.as_ref().and_then(|d| d.triangle_count),
        source_url: None,
    };
    if let Err(e) = tagging::apply_auto_tags(pool, &model_id, &input).await {
        tracing::warn!("auto-tagging failed for {}: {e:?}", file.relative_path);
    }

    Ok(outcome)
}

/// Fill in a 3MF's details, logging a failure rather than dropping the file.
async fn read_threemf_details(
    pool: &SqlitePool,
    model_id: &str,
    file: &DiscoveredFile,
    byte_hash: &str,
    thumb_dir: &Path,
) -> Option<threemf::ThreeMfData> {
    let data = store_threemf_metadata(pool, model_id, file, byte_hash, thumb_dir).await;
    if let Err(e) = &data {
        tracing::warn!("3mf metadata failed for {}: {e:?}", file.relative_path);
    }
    // A damaged file won't read any better next time, but one that couldn't be
    // opened might.
    if !matches!(data, Err(AppError::Io(_))) {
        let recorded = sqlx::query("UPDATE models SET details_version = ? WHERE id = ?")
            .bind(DETAILS_VERSION)
            .bind(model_id)
            .execute(pool)
            .await;
        if let Err(e) = recorded {
            tracing::warn!("failed to record details for {}: {e}", file.relative_path);
        }
    }
    data.ok()
}

/// Re-read an unchanged 3MF whose details came from an older reader. Tags are
/// left alone, or suggestions the user turned down would come back.
async fn refresh_old_details(
    pool: &SqlitePool,
    row: &ExistingRow,
    file: &DiscoveredFile,
    thumb_dir: &Path,
) {
    if file.format != ModelFormat::ThreeMf || row.details_version >= DETAILS_VERSION {
        return;
    }
    if let Some(byte_hash) = row.byte_hash.as_deref() {
        read_threemf_details(pool, &row.id, file, byte_hash, thumb_dir).await;
    }
}

/// Parse a 3MF, cache its embedded thumbnail (content-addressed by byte hash),
/// and upsert the parsed metadata row. Returns the parsed data so the caller can
/// reuse it for auto-tagging without re-parsing the archive.
async fn store_threemf_metadata(
    pool: &SqlitePool,
    model_id: &str,
    file: &DiscoveredFile,
    byte_hash: &str,
    thumb_dir: &Path,
) -> AppResult<threemf::ThreeMfData> {
    let data = threemf::parse(&file.absolute_path)?;

    // Write the thumbnail to the cache, keyed by file hash so identical files
    // share one cached image. Store the absolute path on the model row.
    let mut thumb_path: Option<String> = None;
    if let Some(png) = &data.thumbnail_png {
        let dest = thumb_dir.join(format!("{byte_hash}.png"));
        if !dest.exists() {
            crate::atomic::write_atomic(&dest, png)?;
        }
        thumb_path = Some(dest.to_string_lossy().into_owned());
    }

    if let Some(tp) = &thumb_path {
        sqlx::query("UPDATE models SET thumbnail_path = ? WHERE id = ?")
            .bind(tp)
            .bind(model_id)
            .execute(pool)
            .await?;
    }

    let filament_types_json = if data.filament_types.is_empty() {
        None
    } else {
        serde_json::to_string(&data.filament_types).ok()
    };
    let (bbox_min, bbox_max) = match data.bbox {
        Some((mn, mx)) => (Some(mn), Some(mx)),
        None => (None, None),
    };

    sqlx::query(
        "INSERT INTO model_metadata (model_id, format, plate_count, print_time_seconds, \
         filament_grams, filament_types, nozzle_diameter, layer_height, \
         bbox_min_x, bbox_min_y, bbox_min_z, bbox_max_x, bbox_max_y, bbox_max_z, \
         triangle_count) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(model_id) DO UPDATE SET \
         format = excluded.format, plate_count = excluded.plate_count, \
         print_time_seconds = excluded.print_time_seconds, \
         filament_grams = excluded.filament_grams, filament_types = excluded.filament_types, \
         nozzle_diameter = excluded.nozzle_diameter, layer_height = excluded.layer_height, \
         bbox_min_x = excluded.bbox_min_x, bbox_min_y = excluded.bbox_min_y, \
         bbox_min_z = excluded.bbox_min_z, bbox_max_x = excluded.bbox_max_x, \
         bbox_max_y = excluded.bbox_max_y, bbox_max_z = excluded.bbox_max_z, \
         triangle_count = excluded.triangle_count",
    )
    .bind(model_id)
    .bind(&data.format)
    .bind(data.plate_count)
    .bind(data.print_time_seconds)
    .bind(data.filament_grams)
    .bind(&filament_types_json)
    .bind(data.nozzle_diameter)
    .bind(data.layer_height)
    .bind(bbox_min.map(|b| b[0]))
    .bind(bbox_min.map(|b| b[1]))
    .bind(bbox_min.map(|b| b[2]))
    .bind(bbox_max.map(|b| b[0]))
    .bind(bbox_max.map(|b| b[1]))
    .bind(bbox_max.map(|b| b[2]))
    .bind(data.triangle_count)
    .execute(pool)
    .await?;

    Ok(data)
}

/// The parts of an indexed row needed to tell a moved file from a missing one.
#[derive(sqlx::FromRow)]
struct IndexedPath {
    id: String,
    relative_path: String,
    filename: String,
    size_bytes: i64,
    modified_at: String,
    byte_hash: Option<String>,
}

async fn indexed_paths(pool: &SqlitePool, library_id: &str) -> AppResult<Vec<IndexedPath>> {
    Ok(sqlx::query_as(
        "SELECT id, relative_path, filename, size_bytes, modified_at, byte_hash FROM models \
         WHERE library_id = ? ORDER BY relative_path",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?)
}

/// Keep the rows whose file is no longer at its recorded path.
///
/// Not having seen a path during the walk isn't proof: its folder may have been
/// unreadable. A row only counts as gone when the filesystem says so.
fn without_files(rows: Vec<IndexedPath>, root: &Path, seen: &HashSet<String>) -> Vec<IndexedPath> {
    // On a case-insensitive disk, renaming a.stl to A.stl leaves the old path
    // still answering, so compare against what the walk actually listed.
    let seen_lower: HashSet<String> = seen.iter().map(|p| p.to_lowercase()).collect();
    rows.into_iter()
        .filter(|row| !seen.contains(&row.relative_path))
        .filter(|row| {
            seen_lower.contains(&row.relative_path.to_lowercase())
                || is_gone(root, &row.relative_path)
        })
        .collect()
}

/// A file in a NAS recycle bin has been deleted, even though it can be read.
fn is_gone(root: &Path, relative_path: &str) -> bool {
    use std::io::ErrorKind;
    if disk::in_system_folder(relative_path) {
        return true;
    }
    match std::fs::symlink_metadata(root.join(relative_path)) {
        Ok(_) => false,
        Err(e) => matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

/// Only a run of thousands of files that each moved up one name, with the last
/// one overwritten, gets anywhere near this.
const MAX_PAIRING_ROUNDS: usize = 500;

/// Decide which models moved to which files, as (model, file) positions.
///
/// `gone` models have no file at their old path. `replaced` ones do, but with
/// different contents, and follow `gone` in the numbering. `files` are the
/// files at new paths and at the paths of `replaced` models, with their hashes.
///
/// Matching contents aren't enough when a name is still in use. Back up a file
/// and edit the original, and the backup has the old contents, but the tags
/// belong with the original. So a model only gives up a name that another model
/// takes over, and only takes one over that is being given up. That covers
/// files that swapped names or each moved up one.
fn pair_moves(
    gone: &[IndexedPath],
    replaced: &[IndexedPath],
    files: &[(&DiscoveredFile, String)],
) -> Vec<(usize, usize)> {
    let model = |m: usize| gone.get(m).unwrap_or_else(|| &replaced[m - gone.len()]);
    let mut by_hash: HashMap<&str, Vec<usize>> = HashMap::new();
    for m in 0..gone.len() + replaced.len() {
        if let Some(hash) = model(m).byte_hash.as_deref() {
            by_hash.entry(hash).or_default().push(m);
        }
    }
    let holder: HashMap<&str, usize> = replaced
        .iter()
        .enumerate()
        .map(|(i, row)| (row.relative_path.as_str(), gone.len() + i))
        .collect();
    let holder_of = |f: usize| holder.get(files[f].0.relative_path.as_str()).copied();

    // Pair by contents, drop the pairs that break the rule, and try again
    // without them until none do. Each round rules out at least one pair.
    let mut refused: HashSet<(usize, usize)> = HashSet::new();
    let mut target: HashMap<usize, usize> = HashMap::new(); // model -> file
    for _ in 0..MAX_PAIRING_ROUNDS {
        target.clear();
        let mut taken: HashSet<usize> = HashSet::new();
        // Among identical files, prefer one that completes a swap, then one
        // that kept its filename.
        for pass in 0..3 {
            for (f, (file, hash)) in files.iter().enumerate() {
                if taken.contains(&f) || (pass == 0 && holder_of(f).is_none()) {
                    continue;
                }
                let found = by_hash.get(hash.as_str()).and_then(|models| {
                    models.iter().copied().find(|&m| {
                        !target.contains_key(&m)
                            && !refused.contains(&(m, f))
                            && (pass != 1 || model(m).filename == file.filename)
                    })
                });
                if let Some(m) = found {
                    target.insert(m, f);
                    taken.insert(f);
                }
            }
        }

        let filled: HashSet<usize> = taken.iter().filter_map(|&f| holder_of(f)).collect();
        let broken: Vec<(usize, usize)> = target
            .iter()
            .map(|(&m, &f)| (m, f))
            .filter(|&(m, f)| {
                let name_left_empty = m >= gone.len() && !filled.contains(&m);
                let name_not_given_up = holder_of(f).is_some_and(|h| !target.contains_key(&h));
                name_left_empty || name_not_given_up
            })
            .collect();
        if broken.is_empty() {
            return target.into_iter().collect();
        }
        refused.extend(broken);
    }
    // Too tangled to be worth the wait. Keep the plain moves, from a name no
    // longer in use to one that wasn't, which are right whatever the rest does.
    target.retain(|&m, &mut f| m < gone.len() && holder_of(f).is_none());
    target.into_iter().collect()
}

/// Point existing rows at files that were renamed or moved inside the library,
/// so their tags and notes follow. Returns how many were matched.
///
/// A file is the same model when its contents match a row whose own file is
/// gone or was swapped for another (see `pair_moves`). A path that changed only
/// in letter case is followed even if the contents changed too.
async fn follow_moved_files(
    pool: &SqlitePool,
    library_id: &str,
    root: &Path,
    discovered: &[DiscoveredFile],
    seen: &HashSet<String>,
) -> AppResult<usize> {
    let on_disk: HashMap<&str, &DiscoveredFile> = discovered
        .iter()
        .map(|file| (file.relative_path.as_str(), file))
        .collect();
    let rows = indexed_paths(pool, library_id).await?;
    let known: HashSet<String> = rows.iter().map(|row| row.relative_path.clone()).collect();
    let (present, absent): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|row| seen.contains(&row.relative_path));
    let gone = without_files(absent, root, seen);
    let changed: Vec<IndexedPath> = present
        .into_iter()
        .filter(|row| {
            let file = on_disk[row.relative_path.as_str()];
            row.size_bytes != file.size_bytes as i64
                || row.modified_at != file.modified.to_rfc3339()
        })
        .collect();
    if gone.is_empty() && changed.is_empty() {
        return Ok(0);
    }

    // Only hash files that could match: a different size is a different file.
    let mut sizes: HashMap<i64, usize> = HashMap::new();
    for row in gone.iter().chain(&changed) {
        *sizes.entry(row.size_bytes).or_default() += 1;
    }
    let hash = |file: &DiscoveredFile| {
        hash_file(&file.absolute_path)
            .inspect_err(|e| tracing::warn!("failed to hash {}: {e}", file.relative_path))
            .ok()
    };
    let mut files: Vec<(&DiscoveredFile, String)> = Vec::new();
    for file in discovered {
        let size = file.size_bytes as i64;
        if !known.contains(&file.relative_path) && sizes.contains_key(&size) {
            files.extend(hash(file).map(|hash| (file, hash)));
        }
    }
    let mut replaced: Vec<IndexedPath> = Vec::new();
    for row in changed {
        let file = on_disk[row.relative_path.as_str()];
        let size = file.size_bytes as i64;
        // Its own old size doesn't count: that would be the same model.
        let others = sizes.get(&size).copied().unwrap_or(0) - usize::from(row.size_bytes == size);
        if others == 0 || row.byte_hash.is_none() {
            continue;
        }
        if let Some(hash) = hash(file).filter(|hash| row.byte_hash.as_ref() != Some(hash)) {
            files.push((file, hash));
            replaced.push(row);
        }
    }

    let pairs = pair_moves(&gone, &replaced, &files);
    let followed: HashSet<usize> = pairs.iter().map(|&(m, _)| m).collect();
    let matches: Vec<(String, &DiscoveredFile)> = pairs
        .iter()
        .map(|&(m, f)| {
            let row = gone.get(m).unwrap_or_else(|| &replaced[m - gone.len()]);
            (row.id.clone(), files[f].0)
        })
        .collect();

    // A path that differs only in letter case is still the same model when
    // the file was edited as well, which content can't show. On a
    // case-insensitive disk the old path keeps answering, so a row left behind
    // here could never be followed or removed.
    let matched: HashSet<&str> = matches
        .iter()
        .map(|(_, file)| file.relative_path.as_str())
        .collect();
    let mut by_lowercase_path: HashMap<String, String> = gone
        .into_iter()
        .enumerate()
        .filter(|(m, _)| !followed.contains(m))
        .map(|(_, row)| (row.relative_path.to_lowercase(), row.id))
        .collect();
    let mut recased: Vec<(String, &DiscoveredFile)> = Vec::new();
    for file in discovered {
        if known.contains(&file.relative_path) || matched.contains(file.relative_path.as_str()) {
            continue;
        }
        if let Some(id) = by_lowercase_path.remove(&file.relative_path.to_lowercase()) {
            recased.push((id, file));
        }
    }

    let mut tx = pool.begin().await?;
    // Two rows can't share a path even for a moment, so step aside first. No
    // file has a path like this one: they are all relative.
    for (id, _) in &matches {
        sqlx::query("UPDATE models SET relative_path = '/moving/' || id WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    for (id, file) in &matches {
        sqlx::query(
            "UPDATE models SET relative_path = ?, filename = ?, extension = ?, \
             modified_at = ?, missing_since = NULL WHERE id = ?",
        )
        .bind(&file.relative_path)
        .bind(&file.filename)
        .bind(&file.extension)
        .bind(file.modified.to_rfc3339())
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    // The size and time stay as recorded, so indexing re-reads the edited file.
    for (id, file) in &recased {
        sqlx::query(
            "UPDATE models SET relative_path = ?, filename = ?, extension = ?, \
             missing_since = NULL WHERE id = ?",
        )
        .bind(&file.relative_path)
        .bind(&file.filename)
        .bind(&file.extension)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(matches.len() + recased.len())
}

/// Record which models have no file right now, and clear the mark on any that
/// came back. Nothing is deleted. Returns how many are missing.
async fn update_missing(
    pool: &SqlitePool,
    library_id: &str,
    root: &Path,
    seen: &HashSet<String>,
) -> AppResult<usize> {
    let gone = without_files(indexed_paths(pool, library_id).await?, root, seen);
    let marked: Vec<(String, String)> = sqlx::query_as(
        "SELECT id, relative_path FROM models \
         WHERE library_id = ? AND missing_since IS NOT NULL",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    let mut tx = pool.begin().await?;
    for row in &gone {
        sqlx::query(
            "UPDATE models SET missing_since = datetime('now') \
             WHERE id = ? AND missing_since IS NULL",
        )
        .bind(&row.id)
        .execute(&mut *tx)
        .await?;
    }
    for (id, relative_path) in &marked {
        if seen.contains(relative_path) {
            sqlx::query("UPDATE models SET missing_since = NULL WHERE id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(gone.len())
}

/// Find a model with the same contents to take over another one's tags.
async fn identical_copy(pool: &SqlitePool, id: &str) -> AppResult<Option<String>> {
    // A copy in the same library with the same filename is the likeliest heir.
    let copies: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.id, l.root_path, c.relative_path FROM models m \
         JOIN models c ON c.byte_hash = m.byte_hash AND c.id <> m.id \
         JOIN libraries l ON l.id = c.library_id \
         WHERE m.id = ? AND c.missing_since IS NULL \
         ORDER BY c.library_id <> m.library_id, c.filename <> m.filename, c.relative_path",
    )
    .bind(id)
    .fetch_all(pool)
    .await?;
    let mut out_of_reach = None;
    for (copy, root, relative_path) in copies {
        let root = Path::new(&root);
        if disk::check(root).await != Folder::Ready {
            // It was there at the last scan. That beats losing the tags.
            out_of_reach.get_or_insert(copy);
        } else if root.join(&relative_path).is_file() && !disk::in_system_folder(&relative_path) {
            return Ok(Some(copy));
        }
    }
    Ok(out_of_reach)
}

/// Give a model's tags and notes to an identical file.
///
/// Copy a file, scan, then delete the original, and the tags are left on the
/// original's entry. Suggestions nobody accepted aren't passed on, and nothing
/// the copy already has is replaced.
async fn hand_over(tx: &mut sqlx::SqliteConnection, id: &str, copy: &str) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed, created_at) \
         SELECT ?, tag_id, source, confidence, 1, created_at FROM model_tags \
         WHERE model_id = ? AND confirmed = 1 \
         ON CONFLICT(model_id, tag_id) DO UPDATE SET \
             source = excluded.source, confidence = excluded.confidence, confirmed = 1 \
         WHERE model_tags.confirmed = 0",
    )
    .bind(copy)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE models SET \
             notes = COALESCE(models.notes, old.notes), \
             source_url = COALESCE(models.source_url, old.source_url), \
             source_license = COALESCE(models.source_license, old.source_license) \
         FROM (SELECT notes, source_url, source_license FROM models WHERE id = ?) AS old \
         WHERE models.id = ?",
    )
    .bind(id)
    .bind(copy)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Forget the models marked missing in a library. Their tags go to an identical
/// file if there is one, and are lost otherwise. Only ever called because the
/// user asked. A file that has come back since the last scan is kept.
pub async fn remove_missing(pool: &SqlitePool, library_id: &str) -> AppResult<usize> {
    let root: String = sqlx::query_scalar("SELECT root_path FROM libraries WHERE id = ?")
        .bind(library_id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)?;
    let root = Path::new(&root);
    match disk::check_library(library_id.to_owned(), root).await {
        Folder::Ready => {}
        Folder::Denied => return Err(disk::denied(root)),
        Folder::Silent => return Err(disk::silent(root)),
        Folder::Gone => return Err(AppError::InvalidInput(
            "The library folder isn't available, so Catwalk can't tell which files are really gone"
                .into(),
        )),
    }

    let models: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT id, relative_path, missing_since IS NOT NULL FROM models WHERE library_id = ?",
    )
    .bind(library_id)
    .fetch_all(pool)
    .await?;

    // An unplugged drive can leave its empty mount folder behind, and then
    // every file looks deleted. Nobody wants that cleaned up.
    if models
        .iter()
        .all(|(_, relative_path, _)| is_gone(root, relative_path))
    {
        return Err(AppError::InvalidInput(
            "None of this library's files can be found, so its drive may not be connected. \
             Nothing was removed"
                .into(),
        ));
    }

    // Settle everything that needs the drive before changing the database. A
    // drive that stops answering halfway would otherwise lock it.
    let mut removals: Vec<(String, Option<String>)> = Vec::new();
    for (id, relative_path, marked) in models {
        if marked && is_gone(root, &relative_path) {
            let copy = identical_copy(pool, &id).await?;
            removals.push((id, copy));
        }
    }
    let mut tx = pool.begin().await?;
    for (id, copy) in &removals {
        if let Some(copy) = copy {
            hand_over(&mut tx, id, copy).await?;
        }
        sqlx::query("DELETE FROM models WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(removals.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;
    use std::fs::File;
    use std::io::Write;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    async fn setup() -> (SqlitePool, std::path::PathBuf, std::path::PathBuf, String) {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut root = std::env::temp_dir();
        root.push(format!("catwalk-idx-{}-{}", std::process::id(), n));
        std::fs::create_dir_all(&root).unwrap();
        let thumbs = root.join(".thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();

        let pool = SqlitePoolOptions::new()
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        tagging::seed_vocabulary(&pool).await.unwrap();

        let lib_id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES (?, ?, ?)")
            .bind(&lib_id)
            .bind("test")
            .bind(root.to_string_lossy().to_string())
            .execute(&pool)
            .await
            .unwrap();

        (pool, root, thumbs, lib_id)
    }

    fn write(root: &Path, rel: &str, bytes: &[u8]) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        File::create(&p).unwrap().write_all(bytes).unwrap();
    }

    // A valid binary STL: 80-byte header + u32 count + count*50 bytes.
    fn bin_stl(tris: u32) -> Vec<u8> {
        let mut v = vec![0u8; 80];
        v.extend_from_slice(&tris.to_le_bytes());
        v.extend(std::iter::repeat_n(0u8, tris as usize * 50));
        v
    }

    #[tokio::test]
    async fn indexes_and_skips_unchanged() {
        let (pool, root, thumbs, lib_id) = setup().await;

        write(&root, "a.stl", &bin_stl(1));
        write(&root, "sub/b.obj", b"v 0 0 0\n");
        write(&root, "notes.txt", b"ignore me");

        // First scan: 2 recognized files added.
        let r1 = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(r1.added, 2, "should add 2 model files");
        assert_eq!(r1.total_seen, 2, "txt is ignored");

        // Second scan, nothing changed: both unchanged, no hashing churn.
        let r2 = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(r2.unchanged, 2);
        assert_eq!(r2.added, 0);

        // Delete one file: it is marked missing, not dropped.
        std::fs::remove_file(root.join("a.stl")).unwrap();
        let r3 = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(r3.missing, 1);
        assert_eq!(r3.total_seen, 1);

        // Removing it is a separate, deliberate step.
        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);

        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM models WHERE library_id = ?")
            .bind(&lib_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);

        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unreadable_folder_is_not_mistaken_for_missing_files() {
        use std::os::unix::fs::PermissionsExt;

        let (pool, root, thumbs, lib_id) = setup().await;
        let nested = root.join("restricted");
        std::fs::create_dir_all(&nested).unwrap();
        write(&nested, "kept.obj", b"v 0 0 0\n");

        let first = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(first.added, 1);

        std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&nested).is_ok() {
            // Elevated users (for example root with DAC override) can still read
            // mode-000 directories, so this host cannot exercise the failure path.
            std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::remove_dir_all(&root).ok();
            return;
        }
        // A new readable file shows the rest of the library still gets indexed.
        write(&root, "new.obj", b"v 1 1 1\n");
        let second = scan_library(&pool, &lib_id, &thumbs, |_| {}).await;
        std::fs::set_permissions(&nested, std::fs::Permissions::from_mode(0o700)).unwrap();

        let second = second.expect("one unreadable folder must not fail the scan");
        assert_eq!(second.unreadable, 1);
        assert_eq!(second.added, 1, "readable files are still indexed");
        assert_eq!(second.missing, 0, "unreadable is not the same as gone");
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM models WHERE library_id = ?")
            .bind(&lib_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 2, "the existing row must survive an incomplete walk");

        // A file that really is gone is still noticed.
        std::fs::remove_file(root.join("new.obj")).unwrap();
        let third = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(third.unreadable, 0);
        assert_eq!(third.missing, 1);

        std::fs::remove_dir_all(&root).ok();
    }

    /// STL/OBJ previews are rendered by the app and cached under the file's
    /// hash. When the file is replaced with different contents, the row must
    /// stop pointing at the old picture so a new one gets rendered.
    #[tokio::test]
    async fn changed_file_drops_its_stale_thumbnail() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "part.stl", &bin_stl(1));
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        // What save_thumbnail does once the grid has rendered a preview.
        let old_hash: String = sqlx::query_scalar("SELECT byte_hash FROM models")
            .fetch_one(&pool)
            .await
            .unwrap();
        let old_thumb = thumbs.join(format!("{old_hash}.png"));
        std::fs::write(&old_thumb, b"old preview").unwrap();
        sqlx::query("UPDATE models SET thumbnail_path = ?")
            .bind(old_thumb.to_string_lossy().to_string())
            .execute(&pool)
            .await
            .unwrap();

        // Same contents with a new mtime: the preview is still right.
        sqlx::query("UPDATE models SET modified_at = '2000-01-01T00:00:00+00:00'")
            .execute(&pool)
            .await
            .unwrap();
        let touched = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(touched.unchanged, 1);
        let kept: Option<String> = sqlx::query_scalar("SELECT thumbnail_path FROM models")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(kept.is_some(), "an unchanged file keeps its preview");

        // Different contents under the same name.
        write(&root, "part.stl", &bin_stl(2));
        let changed = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(changed.updated, 1);
        let (new_hash, thumb): (String, Option<String>) =
            sqlx::query_as("SELECT byte_hash, thumbnail_path FROM models")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(new_hash, old_hash);
        assert_eq!(thumb, None, "the old file's preview must not be reused");

        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn relative_paths_use_forward_slashes() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "deep/nested/c.obj", b"v 1 1 1\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        let rel: String = sqlx::query_scalar("SELECT relative_path FROM models LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rel, "deep/nested/c.obj");
        assert!(!rel.contains('\\'));

        std::fs::remove_dir_all(&root).ok();
    }

    /// Give the model at `rel` a tag of its own, named after the path.
    async fn tag(pool: &SqlitePool, rel: &str) {
        sqlx::query("INSERT INTO tags (id, name) VALUES (?1, ?1)")
            .bind(rel)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id) \
             SELECT id, ?1 FROM models WHERE relative_path = ?1",
        )
        .bind(rel)
        .execute(pool)
        .await
        .unwrap();
    }

    /// Every hand-tagged model as (current path, tag, is missing).
    async fn tagged(pool: &SqlitePool) -> Vec<(String, String, bool)> {
        sqlx::query_as(
            "SELECT m.relative_path, mt.tag_id, m.missing_since IS NOT NULL \
             FROM models m JOIN model_tags mt ON mt.model_id = m.id \
             WHERE mt.source = 'manual' ORDER BY mt.tag_id",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    fn row(path: &str, tag: &str, missing: bool) -> (String, String, bool) {
        (path.into(), tag.into(), missing)
    }

    #[tokio::test]
    async fn renamed_and_moved_files_keep_their_tags() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "bracket.obj", b"v 0 0 0\n");
        write(&root, "dragon.obj", b"v 1 0 0\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        tag(&pool, "bracket.obj").await;
        tag(&pool, "dragon.obj").await;

        std::fs::rename(root.join("bracket.obj"), root.join("bracket v2.obj")).unwrap();
        std::fs::create_dir(root.join("Dragons")).unwrap();
        std::fs::rename(root.join("dragon.obj"), root.join("Dragons/dragon.obj")).unwrap();
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.added, r.missing), (2, 0, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("bracket v2.obj", "bracket.obj", false),
                row("Dragons/dragon.obj", "dragon.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn identical_files_keep_separate_tags_when_moved() {
        let (pool, root, thumbs, lib_id) = setup().await;
        for name in ["a.obj", "b.obj", "stays.obj"] {
            write(&root, name, b"v 7 7 7\n");
        }
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        for name in ["a.obj", "b.obj", "stays.obj"] {
            tag(&pool, name).await;
        }

        // b keeps its name; a is renamed to something that sorts before it.
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::rename(root.join("b.obj"), root.join("sub/b.obj")).unwrap();
        std::fs::rename(root.join("a.obj"), root.join("0.obj")).unwrap();
        // A plain copy is a new model, not a move.
        write(&root, "copy.obj", b"v 7 7 7\n");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.added, r.missing), (2, 1, 0));
        assert_eq!(tagged(&pool).await.len(), 3);
        assert!(tagged(&pool)
            .await
            .contains(&row("sub/b.obj", "b.obj", false)));
        assert!(tagged(&pool)
            .await
            .contains(&row("stays.obj", "stays.obj", false)));
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn unplugged_drive_with_an_empty_mount_folder_keeps_tags() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "a.obj", b"v 0 0 0\n");
        write(&root, "b.obj", b"v 1 0 0\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        tag(&pool, "a.obj").await;
        tag(&pool, "b.obj").await;

        let away = root.with_extension("unplugged");
        std::fs::rename(&root, &away).unwrap();
        // No folder at all: the scan fails and changes nothing.
        assert!(scan_library(&pool, &lib_id, &thumbs, |_| {}).await.is_err());
        assert!(remove_missing(&pool, &lib_id).await.is_err());
        std::fs::create_dir(&root).unwrap();
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(r.missing, 2);
        assert_eq!(
            tagged(&pool).await,
            [row("a.obj", "a.obj", true), row("b.obj", "b.obj", true)]
        );
        // One mistaken click here used to cost every tag in the library.
        assert!(remove_missing(&pool, &lib_id).await.is_err());
        assert_eq!(tagged(&pool).await.len(), 2);

        // Reconnect, with one file renamed on another computer meanwhile.
        std::fs::remove_dir(&root).unwrap();
        std::fs::rename(&away, &root).unwrap();
        std::fs::rename(root.join("b.obj"), root.join("c.obj")).unwrap();
        // Back on disk but not rescanned yet: "remove missing" must spare it.
        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(r.missing, 0);
        assert_eq!(tagged(&pool).await, [row("a.obj", "a.obj", false)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn file_that_returns_under_a_new_name_is_recognized() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "a.obj", b"v 0 0 0\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        tag(&pool, "a.obj").await;

        std::fs::remove_file(root.join("a.obj")).unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        write(&root, "later.obj", b"v 0 0 0\n");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.added, r.missing), (1, 0, 0));
        assert_eq!(tagged(&pool).await, [row("later.obj", "a.obj", false)]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn file_renamed_by_case_and_edited_keeps_its_tags() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "bracket.obj", b"v 0 0 0\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        tag(&pool, "bracket.obj").await;

        // Content can't identify it any more, but the path still does.
        std::fs::rename(root.join("bracket.obj"), root.join("Bracket.obj")).unwrap();
        write(&root, "Bracket.obj", b"v 0 0 0\nv 1 1 1\n");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.updated, r.added, r.missing), (1, 1, 0, 0));
        assert_eq!(
            tagged(&pool).await,
            [row("Bracket.obj", "bracket.obj", false)]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A 3MF holding one triangle, 10 x 20 mm.
    fn threemf_file() -> Vec<u8> {
        use std::io::Write;
        let model = br#"<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="10" y="0" z="0"/><vertex x="0" y="20" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("3D/3dmodel.model", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(model).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[tokio::test]
    async fn details_read_by_an_older_version_are_corrected() {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "large mini.3mf", &threemf_file());
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        let width = || async {
            sqlx::query_scalar::<_, Option<f64>>("SELECT bbox_max_x FROM model_metadata")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        assert_eq!(width().await, Some(10.0));

        // As an older version left it: no size, and a suggestion turned down.
        for sql in [
            "UPDATE model_metadata SET bbox_max_x = NULL",
            "UPDATE models SET details_version = 1",
            "DELETE FROM model_tags",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.added, r.updated), (0, 0), "the file itself is unchanged");
        assert_eq!(width().await, Some(10.0));
        let tags: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM model_tags")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tags, 0, "a dismissed suggestion stays dismissed");

        // Once is enough: later scans leave it alone.
        sqlx::query("UPDATE model_metadata SET bbox_max_x = 99")
            .execute(&pool)
            .await
            .unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!(width().await, Some(99.0));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Three tagged files, each named after its contents, already scanned.
    async fn tagged_trio() -> (SqlitePool, std::path::PathBuf, std::path::PathBuf, String) {
        let (pool, root, thumbs, lib_id) = setup().await;
        write(&root, "a.obj", b"v 0 0 0\n");
        write(&root, "b.obj", b"v 10 10 10\n");
        write(&root, "c.obj", b"v 200 200 200\n");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        for name in ["a.obj", "b.obj", "c.obj"] {
            tag(&pool, name).await;
        }
        (pool, root, thumbs, lib_id)
    }

    fn rename(root: &Path, from: &str, to: &str) {
        std::fs::rename(root.join(from), root.join(to)).unwrap();
    }

    #[tokio::test]
    async fn files_that_trade_names_keep_their_own_tags() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;

        rename(&root, "a.obj", "spare");
        rename(&root, "b.obj", "a.obj");
        rename(&root, "spare", "b.obj");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.moved, r.updated, r.added, r.missing), (2, 0, 0, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("b.obj", "a.obj", false),
                row("a.obj", "b.obj", false),
                row("c.obj", "c.obj", false),
            ]
        );

        // All three move round one place.
        rename(&root, "a.obj", "spare");
        rename(&root, "b.obj", "a.obj");
        rename(&root, "c.obj", "b.obj");
        rename(&root, "spare", "c.obj");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.moved, r.updated, r.added, r.missing), (3, 0, 0, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("a.obj", "a.obj", false),
                row("c.obj", "b.obj", false),
                row("b.obj", "c.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_name_handed_down_the_line_keeps_every_tag() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;

        // The last one leaves for a new name and the others each move up.
        std::fs::create_dir(root.join("old")).unwrap();
        rename(&root, "c.obj", "old/c.obj");
        rename(&root, "b.obj", "c.obj");
        rename(&root, "a.obj", "b.obj");
        // A stray copy must not draw the tags away from the real chain.
        write(&root, "0 copy.obj", b"v 0 0 0\n");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.updated, r.added, r.missing), (3, 0, 1, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("b.obj", "a.obj", false),
                row("c.obj", "b.obj", false),
                row("old/c.obj", "c.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn same_sized_files_that_trade_names_keep_their_own_tags() {
        let (pool, root, thumbs, lib_id) = setup().await;
        for (name, body, age) in [("a.obj", b"v 1 1 1\n", 100), ("b.obj", b"v 2 2 2\n", 200)] {
            write(&root, name, body);
            std::fs::File::options()
                .write(true)
                .open(root.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age))
                .unwrap();
        }
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        tag(&pool, "a.obj").await;
        tag(&pool, "b.obj").await;

        rename(&root, "a.obj", "spare");
        rename(&root, "b.obj", "a.obj");
        rename(&root, "spare", "b.obj");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!(r.moved, 2);
        assert_eq!(
            tagged(&pool).await,
            [row("b.obj", "a.obj", false), row("a.obj", "b.obj", false)]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    /// A model only gives up its name when another model takes it over.
    /// Otherwise the file was edited or replaced, and the tags belong with it.
    #[tokio::test]
    async fn editing_or_replacing_a_file_leaves_its_tags_in_place() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;

        // Back up a file, then edit the original.
        std::fs::copy(root.join("a.obj"), root.join("a backup.obj")).unwrap();
        write(&root, "a.obj", b"v 0 0 0\nv 1 1 1\n");
        // Copy one file over another.
        std::fs::copy(root.join("b.obj"), root.join("c.obj")).unwrap();
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!((r.moved, r.updated, r.added, r.missing), (0, 2, 1, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("a.obj", "a.obj", false),
                row("b.obj", "b.obj", false),
                row("c.obj", "c.obj", false),
            ]
        );

        // Rename one file over another. The replaced name keeps its tags, and
        // the other set waits on its missing entry instead of being lost.
        rename(&root, "a.obj", "b.obj");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.moved, r.updated, r.added, r.missing), (0, 1, 0, 1));
        assert_eq!(
            tagged(&pool).await,
            [
                row("a.obj", "a.obj", true),
                row("b.obj", "b.obj", false),
                row("c.obj", "c.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn removing_a_deleted_original_passes_its_tags_to_the_copy() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;
        sqlx::query("UPDATE models SET notes = 'print at 0.2' WHERE relative_path = 'a.obj'")
            .execute(&pool)
            .await
            .unwrap();

        // The copy is scanned before the original goes, so nothing moved.
        std::fs::create_dir(root.join("kept")).unwrap();
        std::fs::copy(root.join("a.obj"), root.join("kept/a.obj")).unwrap();
        std::fs::copy(root.join("a.obj"), root.join("another.obj")).unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        // A suggestion nobody accepted isn't worth passing on. One the copy
        // already has becomes a real tag when the original's was.
        for (path, tag, confirmed) in [
            ("a.obj", "b.obj", 0),
            ("kept/a.obj", "a.obj", 0),
            ("kept/a.obj", "c.obj", 1),
        ] {
            sqlx::query(
                "INSERT INTO model_tags (model_id, tag_id, source, confirmed) \
                 SELECT id, ?2, 'auto-tier2', ?3 FROM models WHERE relative_path = ?1",
            )
            .bind(path)
            .bind(tag)
            .bind(confirmed)
            .execute(&pool)
            .await
            .unwrap();
        }
        std::fs::remove_file(root.join("a.obj")).unwrap();
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.moved, r.missing), (0, 1));

        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);
        let on_copy: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT tag_id, source, confirmed FROM model_tags \
             WHERE model_id = (SELECT id FROM models WHERE relative_path = 'kept/a.obj') \
             ORDER BY tag_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            on_copy,
            [
                ("a.obj".into(), "manual".into(), true),
                ("c.obj".into(), "auto-tier2".into(), true),
            ]
        );
        let notes: Vec<(String, String)> =
            sqlx::query_as("SELECT relative_path, notes FROM models WHERE notes IS NOT NULL")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(notes, [("kept/a.obj".into(), "print at 0.2".into())]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn removing_a_model_renamed_over_another_keeps_both_sets_of_tags() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;
        rename(&root, "a.obj", "b.obj");
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();

        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);
        assert_eq!(
            tagged(&pool).await,
            [
                row("b.obj", "a.obj", false),
                row("b.obj", "b.obj", false),
                row("c.obj", "c.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn a_model_in_a_nas_recycle_bin_counts_as_deleted() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;
        std::fs::create_dir(root.join("#recycle")).unwrap();
        // Earlier versions indexed files in there and let tags follow them in.
        rename(&root, "a.obj", "#recycle/a.obj");
        sqlx::query(
            "UPDATE models SET relative_path = '#recycle/a.obj' WHERE relative_path = 'a.obj'",
        )
        .execute(&pool)
        .await
        .unwrap();
        // This one is deleted now.
        rename(&root, "b.obj", "#recycle/b.obj");

        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.total_seen, r.moved, r.missing), (1, 0, 2));

        // Restoring a file from the bin brings its tags back.
        rename(&root, "#recycle/a.obj", "a.obj");
        rename(&root, "#recycle/b.obj", "b.obj");
        let r = scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        assert_eq!((r.total_seen, r.added, r.missing), (3, 0, 0));
        assert_eq!(
            tagged(&pool).await,
            [
                row("a.obj", "a.obj", false),
                row("b.obj", "b.obj", false),
                row("c.obj", "c.obj", false),
            ]
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn tags_go_to_a_copy_on_a_drive_that_is_away_rather_than_nowhere() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;
        let other = root.with_extension("usb");
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(root.join("a.obj"), other.join("a.obj")).unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('usb', 'USB', ?)")
            .bind(other.to_string_lossy().as_ref())
            .execute(&pool)
            .await
            .unwrap();
        scan_library(&pool, "usb", &thumbs, |_| {}).await.unwrap();
        std::fs::remove_file(root.join("a.obj")).unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        std::fs::remove_dir_all(&other).unwrap();

        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);
        let library: String = sqlx::query_scalar(
            "SELECT library_id FROM models WHERE id = \
             (SELECT model_id FROM model_tags WHERE tag_id = 'a.obj')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(library, "usb");
        std::fs::remove_dir_all(&root).ok();
    }

    #[tokio::test]
    async fn tags_reach_a_copy_in_another_library_but_never_a_deleted_one() {
        let (pool, root, thumbs, lib_id) = tagged_trio().await;
        let other = root.with_extension("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(root.join("a.obj"), other.join("a.obj")).unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('other', 'Other', ?)")
            .bind(other.to_string_lossy().as_ref())
            .execute(&pool)
            .await
            .unwrap();
        scan_library(&pool, "other", &thumbs, |_| {}).await.unwrap();
        // This copy is deleted as well, but no scan has noticed yet.
        std::fs::copy(root.join("a.obj"), root.join("z.obj")).unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        std::fs::remove_file(root.join("a.obj")).unwrap();
        scan_library(&pool, &lib_id, &thumbs, |_| {}).await.unwrap();
        std::fs::remove_file(root.join("z.obj")).unwrap();

        assert_eq!(remove_missing(&pool, &lib_id).await.unwrap(), 1);
        let library: String = sqlx::query_scalar(
            "SELECT library_id FROM models WHERE id = \
             (SELECT model_id FROM model_tags WHERE tag_id = 'a.obj')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(library, "other");
        std::fs::remove_dir_all(&root).ok();
        std::fs::remove_dir_all(&other).ok();
    }
}
