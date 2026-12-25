//! Vocabulary seeding + deterministic auto-tagging.
//!
//! - **Tier 1** is metadata-derived and high-confidence: material from filament
//!   type, slicer from the 3MF flavor, size from the bounding box, poly count,
//!   and source from a download URL.
//! - **Tier 2** is filename keyword matching against the vocabulary aliases
//!   (word-boundary, case-insensitive, longest phrase wins) — lower confidence.
//!
//! Both tiers are written as *unconfirmed suggestions* (`confirmed = 0`) and
//! never clobber an existing assignment (manual or already-confirmed), so a
//! re-scan preserves the user's curation.

use crate::error::AppResult;
use crate::vocab::vocab;
use sqlx::SqlitePool;
use std::collections::HashSet;

/// Insert every vocabulary tag, ignoring ones that already exist. Idempotent.
///
/// Tag names are unique as well as ids, so a tag the user already made under
/// the same name as a vocabulary entry is left alone and that entry is skipped.
/// It must not stop the rest of the vocabulary from being seeded.
pub async fn seed_vocabulary(pool: &SqlitePool) -> AppResult<()> {
    for t in &vocab().tags {
        sqlx::query("INSERT OR IGNORE INTO tags (id, name, color, category) VALUES (?, ?, ?, ?)")
            .bind(&t.id)
            .bind(&t.label)
            .bind(&t.color)
            .bind(&t.category)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Inputs the auto-tagger reasons over. Borrows so callers can build it cheaply.
#[derive(Debug, Default)]
pub struct AutoTagInput<'a> {
    pub filename: &'a str,
    /// Refined format string, e.g. `3mf-bambu` (drives the slicer tag).
    pub format: Option<&'a str>,
    pub filament_types: &'a [String],
    /// `(min_xyz, max_xyz)` in millimeters.
    pub bbox: Option<([f64; 3], [f64; 3])>,
    pub triangle_count: Option<i64>,
    pub source_url: Option<&'a str>,
}

/// A single derived tag assignment.
#[derive(Debug, Clone, PartialEq)]
pub struct TagAssignment {
    pub tag_id: String,
    pub source: String, // "auto-tier1" | "auto-tier2"
    pub confidence: f64,
}

/// Compute deterministic tag assignments for a model. Pure (no DB) so it's unit
/// testable; `apply_auto_tags` persists the result.
pub fn auto_tag(input: &AutoTagInput) -> Vec<TagAssignment> {
    let v = vocab();
    let mut out: Vec<TagAssignment> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    // ---- Tier 1: material from filament types ----
    if !input.filament_types.is_empty() {
        let hay = padded(&input.filament_types.join(" "));
        for t in v.tags.iter().filter(|t| t.category == "material") {
            if t.aliases.iter().any(|a| word_match(&hay, a)) {
                push(&mut out, &mut seen, &t.id, "auto-tier1", 1.0);
            }
        }
    }

    // ---- Tier 1: slicer from 3MF flavor ----
    if let Some(fmt) = input.format {
        let slicer = match fmt {
            "3mf-bambu" => Some("slicer-bambu"),
            "3mf-orca" => Some("slicer-orca"),
            "3mf-prusa" => Some("slicer-prusa"),
            "3mf-cura" => Some("slicer-cura"),
            _ => None,
        };
        if let Some(id) = slicer {
            push(&mut out, &mut seen, id, "auto-tier1", 1.0);
        }
    }

    // ---- Tier 1: size from bounding box ----
    if let Some((mn, mx)) = input.bbox {
        let longest = (mx[0] - mn[0]).max(mx[1] - mn[1]).max(mx[2] - mn[2]);
        if longest >= v.heuristics.large_min_bbox_mm {
            push(&mut out, &mut seen, "attr-large", "auto-tier1", 1.0);
        } else if longest > 0.0 && longest <= v.heuristics.tiny_max_bbox_mm {
            push(&mut out, &mut seen, "attr-tiny", "auto-tier1", 1.0);
        }
    }

    // ---- Tier 1: high poly ----
    if let Some(tris) = input.triangle_count {
        if tris >= v.heuristics.high_poly_min_triangles {
            push(&mut out, &mut seen, "attr-high-poly", "auto-tier1", 1.0);
        }
    }

    // ---- Tier 1: source from URL ----
    if let Some(url) = input.source_url {
        let hay = padded(url);
        for t in v.tags.iter().filter(|t| t.category == "source") {
            if t.aliases.iter().any(|a| word_match(&hay, a)) {
                push(&mut out, &mut seen, &t.id, "auto-tier1", 1.0);
            }
        }
    }

    // ---- Tier 2: filename keyword matching (all categories) ----
    for id in filename_tags(input.filename) {
        push(&mut out, &mut seen, id, "auto-tier2", 0.6);
    }

    out
}

/// Compute and persist auto-tags for a model. Existing assignments win.
pub async fn apply_auto_tags(
    pool: &SqlitePool,
    model_id: &str,
    input: &AutoTagInput<'_>,
) -> AppResult<usize> {
    let assignments = auto_tag(input);
    let mut applied = 0;
    for a in assignments {
        // A vocabulary tag can be absent (see seed_vocabulary). Skip that one
        // suggestion rather than fail the insert and lose the rest.
        let res = sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed) \
             SELECT ?, ?, ?, ?, 0 WHERE EXISTS (SELECT 1 FROM tags WHERE id = ?) \
             ON CONFLICT(model_id, tag_id) DO NOTHING",
        )
        .bind(model_id)
        .bind(&a.tag_id)
        .bind(&a.source)
        .bind(a.confidence)
        .bind(&a.tag_id)
        .execute(pool)
        .await?;
        applied += res.rows_affected() as usize;
    }
    Ok(applied)
}

/// Drop filename suggestions that the current vocabulary no longer makes.
///
/// A scan skips files that haven't changed, so a wrong guess would otherwise
/// outlive the rule behind it. Runs once per vocabulary version. Tags that were
/// added or accepted by hand are never touched, and nothing is added, so a
/// dismissed suggestion stays dismissed.
pub async fn drop_outdated_suggestions(pool: &SqlitePool) -> AppResult<usize> {
    const KEY: &str = "tag_vocabulary_version";
    let current = vocab().version.to_string();
    let checked: Option<String> =
        sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
            .bind(KEY)
            .fetch_optional(pool)
            .await?;
    if checked.as_deref() == Some(current.as_str()) {
        return Ok(0);
    }

    let suggestions: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT mt.model_id, mt.tag_id, m.filename \
         FROM model_tags mt JOIN models m ON m.id = mt.model_id \
         WHERE mt.source = 'auto-tier2' AND mt.confirmed = 0",
    )
    .fetch_all(pool)
    .await?;
    let mut tx = pool.begin().await?;
    let mut dropped = 0;
    for (model_id, tag_id, filename) in suggestions {
        if filename_tags(&filename).contains(&tag_id.as_str()) {
            continue;
        }
        sqlx::query("DELETE FROM model_tags WHERE model_id = ? AND tag_id = ?")
            .bind(model_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await?;
        dropped += 1;
    }
    sqlx::query(
        "INSERT INTO app_settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(KEY)
    .bind(current)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(dropped)
}

// ---- Matching helpers ----

/// Vocabulary tags whose words appear in a filename.
///
/// A phrase inside a longer one that also matched doesn't count: "no supports"
/// isn't about supports, and an "A1 mini" isn't a miniature.
fn filename_tags(filename: &str) -> Vec<&'static str> {
    let hay = padded(&file_stem(filename));
    let words: Vec<&str> = hay.split_whitespace().collect();
    let mut matches: Vec<(usize, usize, &'static str)> = Vec::new(); // start, end, tag
    for tag in &vocab().tags {
        for alias in &tag.aliases {
            let alias = padded(alias);
            let phrase: Vec<&str> = alias.split_whitespace().collect();
            if phrase.is_empty() {
                continue;
            }
            for (start, window) in words.windows(phrase.len()).enumerate() {
                if window == phrase {
                    matches.push((start, start + phrase.len(), &tag.id));
                }
            }
        }
    }
    let inside_a_longer_one = |&(start, end, _): &(usize, usize, &str)| {
        matches
            .iter()
            .any(|&(s, e, _)| s <= start && end <= e && e - s > end - start)
    };
    let mut ids: Vec<&'static str> = Vec::new();
    for found in &matches {
        if !inside_a_longer_one(found) && !ids.contains(&found.2) {
            ids.push(found.2);
        }
    }
    ids
}

fn push(
    out: &mut Vec<TagAssignment>,
    seen: &mut HashSet<String>,
    id: &str,
    source: &str,
    confidence: f64,
) {
    if seen.insert(id.to_string()) {
        out.push(TagAssignment {
            tag_id: id.to_string(),
            source: source.to_string(),
            confidence,
        });
    }
}

/// Lowercase, replace every non-alphanumeric char with a space, collapse runs,
/// and pad with a leading/trailing space so word-boundary checks are simple
/// substring tests.
fn padded(s: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            cur.extend(ch.to_lowercase());
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    format!(" {} ", words.join(" "))
}

/// Does `alias` appear as a whole word (or whole multi-word phrase) in the
/// already-`padded` haystack?
fn word_match(padded_haystack: &str, alias: &str) -> bool {
    let needle = padded(alias);
    let trimmed = needle.trim();
    if trimmed.is_empty() {
        return false;
    }
    padded_haystack.contains(&format!(" {trimmed} "))
}

/// Filename without its final extension.
fn file_stem(filename: &str) -> String {
    match filename.rsplit_once('.') {
        Some((stem, _ext)) if !stem.is_empty() => stem.to_string(),
        _ => filename.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_and_slicer_from_metadata() {
        let fils = vec!["PLA".to_string()];
        let input = AutoTagInput {
            filename: "widget.3mf",
            format: Some("3mf-bambu"),
            filament_types: &fils,
            ..Default::default()
        };
        let tags = auto_tag(&input);
        let ids: Vec<&str> = tags.iter().map(|t| t.tag_id.as_str()).collect();
        assert!(ids.contains(&"material-pla"));
        assert!(ids.contains(&"slicer-bambu"));
        // Tier-1 confidence for metadata-derived tags.
        let pla = tags.iter().find(|t| t.tag_id == "material-pla").unwrap();
        assert_eq!(pla.source, "auto-tier1");
    }

    #[test]
    fn size_from_bbox() {
        let big = AutoTagInput {
            filename: "x.3mf",
            bbox: Some(([0.0, 0.0, 0.0], [200.0, 50.0, 20.0])),
            ..Default::default()
        };
        let ids: Vec<String> = auto_tag(&big).into_iter().map(|t| t.tag_id).collect();
        assert!(ids.contains(&"attr-large".to_string()));

        let small = AutoTagInput {
            filename: "x.3mf",
            bbox: Some(([0.0, 0.0, 0.0], [10.0, 10.0, 10.0])),
            ..Default::default()
        };
        let ids: Vec<String> = auto_tag(&small).into_iter().map(|t| t.tag_id).collect();
        assert!(ids.contains(&"attr-tiny".to_string()));
    }

    #[test]
    fn filename_keywords_are_tier2() {
        let input = AutoTagInput {
            filename: "Cute_Dragon_keychain_x1c.stl",
            ..Default::default()
        };
        let tags = auto_tag(&input);
        let ids: Vec<&str> = tags.iter().map(|t| t.tag_id.as_str()).collect();
        assert!(ids.contains(&"subject-dragon"));
        assert!(ids.contains(&"subject-keychain"));
        assert!(ids.contains(&"printer-bambu-x1")); // matches "x1c" alias
        for t in &tags {
            assert_eq!(t.source, "auto-tier2");
        }
    }

    #[test]
    fn no_false_substring_matches() {
        // "abs" must not match inside "absolute".
        let input = AutoTagInput {
            filename: "absolute_unit.stl",
            ..Default::default()
        };
        let ids: Vec<String> = auto_tag(&input).into_iter().map(|t| t.tag_id).collect();
        assert!(!ids.contains(&"material-abs".to_string()));
    }

    #[test]
    fn filenames_get_the_tags_they_name_and_no_others() {
        for (filename, expected) in [
            // Used to be a Prusa Mini, and Tiny as well.
            ("goblin_mini.stl", vec!["category-miniature"]),
            ("prusa_mini_feet.stl", vec!["printer-prusa-mini"]),
            ("A1 mini riser.stl", vec!["printer-bambu-a1"]),
            // Used to be a Voron.
            ("part_2_4.stl", vec![]),
            ("widget v0.stl", vec![]),
            // Used to be suggested both ways at once.
            ("boat_no_supports.stl", vec!["attr-no-supports"]),
            ("vase mode lamp.stl", vec!["attr-vase-mode"]),
            ("tool holder.stl", vec!["category-organization"]),
            // The words around a longer phrase still count.
            (
                "mini tool holder.stl",
                vec!["category-miniature", "category-organization"],
            ),
            // A printer brand isn't a slicer, and most cases aren't electronics.
            ("Prusa MK4 fan duct.stl", vec!["printer-prusa-mk4"]),
            ("glasses case.stl", vec![]),
            ("spacer 32mm.stl", vec![]),
        ] {
            assert_eq!(filename_tags(filename), expected, "{filename}");
        }
    }

    #[tokio::test]
    async fn outdated_guesses_go_once_and_curated_tags_stay() {
        let pool = crate::db::memory_pool().await;
        seed_vocabulary(&pool).await.unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('lib', 'lib', '/x')")
            .execute(&pool)
            .await
            .unwrap();
        for file in ["goblin_mini.stl", "accepted_mini.stl"] {
            sqlx::query(
                "INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) \
                 VALUES (?1, 'lib', ?1, ?1, 'stl', 1, 'now')",
            )
            .bind(file)
            .execute(&pool)
            .await
            .unwrap();
        }
        let add = |file: &'static str, tag: &'static str, source: &'static str, confirmed: i64| {
            sqlx::query(
                "INSERT INTO model_tags (model_id, tag_id, source, confirmed) VALUES (?, ?, ?, ?)",
            )
            .bind(file)
            .bind(tag)
            .bind(source)
            .bind(confirmed)
            .execute(&pool)
        };
        add("goblin_mini.stl", "category-miniature", "auto-tier2", 0)
            .await
            .unwrap();
        add("goblin_mini.stl", "printer-prusa-mini", "auto-tier2", 0)
            .await
            .unwrap();
        add("goblin_mini.stl", "attr-tiny", "auto-tier1", 0)
            .await
            .unwrap();
        add("goblin_mini.stl", "printer-voron", "manual", 1)
            .await
            .unwrap();
        add("accepted_mini.stl", "printer-prusa-mini", "auto-tier2", 1)
            .await
            .unwrap();

        assert_eq!(drop_outdated_suggestions(&pool).await.unwrap(), 1);
        let left: Vec<(String, String)> =
            sqlx::query_as("SELECT model_id, tag_id FROM model_tags ORDER BY model_id, tag_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        let left: Vec<(&str, &str)> = left.iter().map(|(m, t)| (&**m, &**t)).collect();
        assert_eq!(
            left,
            [
                ("accepted_mini.stl", "printer-prusa-mini"),
                ("goblin_mini.stl", "attr-tiny"),
                ("goblin_mini.stl", "category-miniature"),
                ("goblin_mini.stl", "printer-voron"),
            ]
        );

        // Once per version: later launches don't look again.
        add("goblin_mini.stl", "printer-prusa-mini", "auto-tier2", 0)
            .await
            .unwrap();
        assert_eq!(drop_outdated_suggestions(&pool).await.unwrap(), 0);
    }

    /// A tag the user made by hand can share its name with a vocabulary entry
    /// that a later version adds. That one entry is skipped; everything else
    /// still seeds, and auto-tagging carries on without the skipped tag.
    #[tokio::test]
    async fn user_tag_with_a_vocabulary_name_does_not_block_seeding() {
        let pool = crate::db::memory_pool().await;
        let pla = vocab()
            .tags
            .iter()
            .find(|t| t.id == "material-pla")
            .unwrap();
        sqlx::query("INSERT INTO tags (id, name) VALUES ('user-made', ?)")
            .bind(pla.label.to_uppercase())
            .execute(&pool)
            .await
            .unwrap();

        seed_vocabulary(&pool).await.unwrap();
        let seeded: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tags WHERE id != 'user-made'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(seeded as usize, vocab().tags.len() - 1);

        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('lib', 'lib', '/x')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) \
             VALUES ('m', 'lib', 'widget.3mf', 'widget.3mf', '3mf', 1, 'now')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let fils = vec!["PLA".to_string()];
        let input = AutoTagInput {
            filename: "widget.3mf",
            format: Some("3mf-bambu"),
            filament_types: &fils,
            ..Default::default()
        };
        // material-pla is missing, slicer-bambu is not.
        apply_auto_tags(&pool, "m", &input).await.unwrap();
        let tags: Vec<String> =
            sqlx::query_scalar("SELECT tag_id FROM model_tags WHERE model_id = 'm'")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(tags, vec!["slicer-bambu".to_string()]);
    }
}
