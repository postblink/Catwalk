//! Tauri commands for reading and editing tags.

use crate::error::{AppError, AppResult};
use crate::AppState;
use serde::Serialize;
use sqlx::SqlitePool;
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub category: Option<String>,
}

/// A tag plus how many models in scope carry it (drives the sidebar).
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TagCount {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub category: Option<String>,
    pub count: i64,
}

/// A tag as it applies to one model (with assignment provenance).
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ModelTag {
    pub tag_id: String,
    pub name: String,
    pub color: Option<String>,
    pub category: Option<String>,
    pub source: String,
    pub confidence: Option<f64>,
    pub confirmed: i64, // 0/1
}

/// List tags in use, optionally scoped to one library, ordered by frequency.
/// Suggestions nobody has accepted aren't tags yet: see `list_suggested_tags`.
#[tauri::command]
pub async fn list_tags(
    state: State<'_, AppState>,
    library_id: Option<String>,
) -> AppResult<Vec<TagCount>> {
    let db = state.db.lock().await;
    list_tags_in(&db.pool, library_id.as_deref(), true).await
}

/// Tags that were only suggested, with how many models each is suggested for.
#[tauri::command]
pub async fn list_suggested_tags(
    state: State<'_, AppState>,
    library_id: String,
) -> AppResult<Vec<TagCount>> {
    let db = state.db.lock().await;
    list_tags_in(&db.pool, Some(&library_id), false).await
}

async fn list_tags_in(
    pool: &SqlitePool,
    library_id: Option<&str>,
    accepted: bool,
) -> AppResult<Vec<TagCount>> {
    let rows = sqlx::query_as::<_, TagCount>(
        "SELECT t.id, t.name, t.color, t.category, COUNT(mt.model_id) AS count \
         FROM tags t \
         JOIN model_tags mt ON mt.tag_id = t.id \
         JOIN models m ON m.id = mt.model_id \
         WHERE (?1 IS NULL OR m.library_id = ?1) AND mt.confirmed = ?2 \
         GROUP BY t.id, t.name, t.color, t.category \
         ORDER BY count DESC, t.name COLLATE NOCASE ASC",
    )
    .bind(library_id)
    .bind(accepted)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// All tags applied to a model, confirmed first.
#[tauri::command]
pub async fn list_model_tags(
    state: State<'_, AppState>,
    model_id: String,
) -> AppResult<Vec<ModelTag>> {
    let db = state.db.lock().await;
    list_model_tags_in(&db.pool, &model_id).await
}

async fn list_model_tags_in(pool: &SqlitePool, model_id: &str) -> AppResult<Vec<ModelTag>> {
    let rows = sqlx::query_as::<_, ModelTag>(
        "SELECT mt.tag_id, t.name, t.color, t.category, mt.source, mt.confidence, mt.confirmed \
         FROM model_tags mt JOIN tags t ON t.id = mt.tag_id \
         WHERE mt.model_id = ? \
         ORDER BY mt.confirmed DESC, t.category, t.name COLLATE NOCASE ASC",
    )
    .bind(model_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Attach an existing tag to a model as a confirmed, manual assignment.
#[tauri::command]
pub async fn add_model_tag(
    state: State<'_, AppState>,
    model_id: String,
    tag_id: String,
) -> AppResult<()> {
    let db = state.db.lock().await;
    add_model_tag_in(&db.pool, &model_id, &tag_id).await
}

async fn add_model_tag_in(pool: &SqlitePool, model_id: &str, tag_id: &str) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO model_tags (model_id, tag_id, source, confirmed) \
         VALUES (?, ?, 'manual', 1) \
         ON CONFLICT(model_id, tag_id) DO UPDATE SET source = 'manual', confirmed = 1",
    )
    .bind(model_id)
    .bind(tag_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Create a tag by free-text name (or reuse an existing one of the same name)
/// and attach it to the model. Returns the resolved tag.
#[tauri::command]
pub async fn create_and_add_tag(
    state: State<'_, AppState>,
    model_id: String,
    name: String,
) -> AppResult<Tag> {
    let db = state.db.lock().await;
    create_and_add_tag_in(&db.pool, &model_id, &name).await
}

async fn create_and_add_tag_in(pool: &SqlitePool, model_id: &str, name: &str) -> AppResult<Tag> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Tag name is required".into()));
    }

    // Reuse an existing tag with the same name (case-insensitive).
    let existing = sqlx::query_as::<_, Tag>(
        "SELECT id, name, color, category FROM tags WHERE name = ? COLLATE NOCASE",
    )
    .bind(trimmed)
    .fetch_optional(pool)
    .await?;

    let tag = if let Some(tag) = existing {
        tag
    } else {
        let id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tags (id, name) VALUES (?, ?)")
            .bind(&id)
            .bind(trimmed)
            .execute(pool)
            .await?;
        Tag {
            id,
            name: trimmed.to_string(),
            color: None,
            category: None,
        }
    };

    sqlx::query(
        "INSERT INTO model_tags (model_id, tag_id, source, confirmed) \
         VALUES (?, ?, 'manual', 1) \
         ON CONFLICT(model_id, tag_id) DO UPDATE SET source = 'manual', confirmed = 1",
    )
    .bind(model_id)
    .bind(&tag.id)
    .execute(pool)
    .await?;

    Ok(tag)
}

/// Attach a tag (by free-text name, created if new) to many models at once as
/// confirmed manual assignments. Resolves/creates the tag and inserts every
/// assignment inside one transaction so a partial failure leaves no half-tagged
/// selection. Returns the resolved tag.
#[tauri::command]
pub async fn bulk_add_tag(
    state: State<'_, AppState>,
    model_ids: Vec<String>,
    name: String,
) -> AppResult<Tag> {
    let db = state.db.lock().await;
    bulk_add_tag_in(&db.pool, &model_ids, &name).await
}

async fn bulk_add_tag_in(pool: &SqlitePool, model_ids: &[String], name: &str) -> AppResult<Tag> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Tag name is required".into()));
    }
    if model_ids.is_empty() {
        return Err(AppError::InvalidInput("No models selected".into()));
    }

    let mut tx = pool.begin().await?;

    // Reuse an existing tag with the same name (case-insensitive), else create.
    let existing = sqlx::query_as::<_, Tag>(
        "SELECT id, name, color, category FROM tags WHERE name = ? COLLATE NOCASE",
    )
    .bind(trimmed)
    .fetch_optional(&mut *tx)
    .await?;

    let tag = if let Some(tag) = existing {
        tag
    } else {
        let id = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO tags (id, name) VALUES (?, ?)")
            .bind(&id)
            .bind(trimmed)
            .execute(&mut *tx)
            .await?;
        Tag {
            id,
            name: trimmed.to_string(),
            color: None,
            category: None,
        }
    };

    for model_id in model_ids {
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id, source, confirmed) \
             VALUES (?, ?, 'manual', 1) \
             ON CONFLICT(model_id, tag_id) DO UPDATE SET source = 'manual', confirmed = 1",
        )
        .bind(model_id)
        .bind(&tag.id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(tag)
}

/// Confirm an auto-suggested tag (keeps its provenance, flips `confirmed`).
#[tauri::command]
pub async fn confirm_model_tag(
    state: State<'_, AppState>,
    model_id: String,
    tag_id: String,
) -> AppResult<()> {
    let db = state.db.lock().await;
    confirm_model_tag_in(&db.pool, &model_id, &tag_id).await
}

async fn confirm_model_tag_in(pool: &SqlitePool, model_id: &str, tag_id: &str) -> AppResult<()> {
    sqlx::query("UPDATE model_tags SET confirmed = 1 WHERE model_id = ? AND tag_id = ?")
        .bind(model_id)
        .bind(tag_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Accept or dismiss one suggested tag on many models at once, all or nothing.
/// Tags that were already accepted are never touched.
#[tauri::command]
pub async fn answer_suggestion(
    state: State<'_, AppState>,
    model_ids: Vec<String>,
    tag_id: String,
    accept: bool,
) -> AppResult<()> {
    let db = state.db.lock().await;
    answer_suggestion_in(&db.pool, &model_ids, &tag_id, accept).await
}

async fn answer_suggestion_in(
    pool: &SqlitePool,
    model_ids: &[String],
    tag_id: &str,
    accept: bool,
) -> AppResult<()> {
    let sql = if accept {
        "UPDATE model_tags SET confirmed = 1 WHERE model_id = ? AND tag_id = ? AND confirmed = 0"
    } else {
        "DELETE FROM model_tags WHERE model_id = ? AND tag_id = ? AND confirmed = 0"
    };
    let mut tx = pool.begin().await?;
    for model_id in model_ids {
        sqlx::query(sql)
            .bind(model_id)
            .bind(tag_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Remove a tag from a model.
#[tauri::command]
pub async fn remove_model_tag(
    state: State<'_, AppState>,
    model_id: String,
    tag_id: String,
) -> AppResult<()> {
    let db = state.db.lock().await;
    remove_model_tag_in(&db.pool, &model_id, &tag_id).await
}

async fn remove_model_tag_in(pool: &SqlitePool, model_id: &str, tag_id: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM model_tags WHERE model_id = ? AND tag_id = ?")
        .bind(model_id)
        .bind(tag_id)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memory_pool;

    async fn seed_library(pool: &SqlitePool, id: &str) {
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES (?, ?, ?)")
            .bind(id)
            .bind(id)
            .bind(format!("/tmp/{id}"))
            .execute(pool)
            .await
            .unwrap();
    }

    async fn seed_model(pool: &SqlitePool, id: &str, library_id: &str) {
        sqlx::query(
            "INSERT INTO models (id, library_id, relative_path, filename, extension, size_bytes, modified_at) \
             VALUES (?, ?, ?, ?, 'stl', 1, '2026-01-01T00:00:00Z')",
        )
        .bind(id)
        .bind(library_id)
        .bind(format!("{id}.stl"))
        .bind(format!("{id}.stl"))
        .execute(pool)
        .await
        .unwrap();
    }

    async fn tag_count(pool: &SqlitePool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM tags")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn create_and_add_reuses_a_tag_case_insensitively() {
        let pool = memory_pool().await;
        seed_library(&pool, "lib").await;
        seed_model(&pool, "m1", "lib").await;
        seed_model(&pool, "m2", "lib").await;

        let first = create_and_add_tag_in(&pool, "m1", "  Bracket ")
            .await
            .unwrap();
        assert_eq!(first.name, "Bracket");
        let second = create_and_add_tag_in(&pool, "m2", "bracket").await.unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.name, "Bracket");
        assert_eq!(tag_count(&pool).await, 1);

        let on_m2 = list_model_tags_in(&pool, "m2").await.unwrap();
        assert_eq!(on_m2.len(), 1);
        assert_eq!(on_m2[0].source, "manual");
        assert_eq!(on_m2[0].confirmed, 1);
    }

    #[tokio::test]
    async fn create_and_add_rejects_a_blank_name() {
        let pool = memory_pool().await;
        seed_library(&pool, "lib").await;
        seed_model(&pool, "m1", "lib").await;
        let err = create_and_add_tag_in(&pool, "m1", " \t ")
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert_eq!(tag_count(&pool).await, 0);
    }

    #[tokio::test]
    async fn list_tags_counts_by_library_and_orders_by_frequency() {
        let pool = memory_pool().await;
        seed_library(&pool, "a").await;
        seed_library(&pool, "b").await;
        for m in ["a1", "a2"] {
            seed_model(&pool, m, "a").await;
        }
        seed_model(&pool, "b1", "b").await;

        bulk_add_tag_in(
            &pool,
            &["a1".to_string(), "a2".to_string(), "b1".to_string()],
            "Gear",
        )
        .await
        .unwrap();
        create_and_add_tag_in(&pool, "b1", "Vase").await.unwrap();

        let all = list_tags_in(&pool, None, true).await.unwrap();
        let summary: Vec<(&str, i64)> = all.iter().map(|t| (t.name.as_str(), t.count)).collect();
        assert_eq!(summary, vec![("Gear", 3), ("Vase", 1)]);

        let only_a = list_tags_in(&pool, Some("a"), true).await.unwrap();
        let summary: Vec<(&str, i64)> = only_a.iter().map(|t| (t.name.as_str(), t.count)).collect();
        assert_eq!(summary, vec![("Gear", 2)]);
    }

    #[tokio::test]
    async fn bulk_add_rejects_an_empty_selection() {
        let pool = memory_pool().await;
        let err = bulk_add_tag_in(&pool, &[], "Gear").await.unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert_eq!(tag_count(&pool).await, 0);
    }

    #[tokio::test]
    async fn bulk_add_leaves_nothing_behind_when_one_insert_fails() {
        let pool = memory_pool().await;
        seed_library(&pool, "lib").await;
        seed_model(&pool, "m1", "lib").await;

        // "missing" violates the models foreign key, so the transaction must
        // roll back: no new tag and no assignment on m1.
        let result =
            bulk_add_tag_in(&pool, &["m1".to_string(), "missing".to_string()], "Gear").await;
        assert!(matches!(result, Err(AppError::Db(_))));
        assert_eq!(tag_count(&pool).await, 0);
        assert!(list_model_tags_in(&pool, "m1").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn add_confirm_and_remove_round_trip() {
        let pool = memory_pool().await;
        seed_library(&pool, "lib").await;
        seed_model(&pool, "m1", "lib").await;
        sqlx::query("INSERT INTO tags (id, name, category) VALUES ('t-auto', 'zeta', 'subject'), ('t-man', 'Alpha', 'subject')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id, source, confidence, confirmed) \
             VALUES ('m1', 't-auto', 'auto-tier1', 0.8, 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        add_model_tag_in(&pool, "m1", "t-man").await.unwrap();

        // Confirmed tags come first, whatever their name.
        let tags = list_model_tags_in(&pool, "m1").await.unwrap();
        let order: Vec<(&str, i64)> = tags
            .iter()
            .map(|t| (t.tag_id.as_str(), t.confirmed))
            .collect();
        assert_eq!(order, vec![("t-man", 1), ("t-auto", 0)]);

        // Confirming keeps the auto provenance and confidence.
        confirm_model_tag_in(&pool, "m1", "t-auto").await.unwrap();
        let tags = list_model_tags_in(&pool, "m1").await.unwrap();
        let auto = tags.iter().find(|t| t.tag_id == "t-auto").unwrap();
        assert_eq!(auto.confirmed, 1);
        assert_eq!(auto.source, "auto-tier1");
        assert_eq!(auto.confidence, Some(0.8));

        // Adding it manually again turns it into a manual assignment.
        add_model_tag_in(&pool, "m1", "t-auto").await.unwrap();
        let tags = list_model_tags_in(&pool, "m1").await.unwrap();
        assert!(tags.iter().all(|t| t.source == "manual"));

        remove_model_tag_in(&pool, "m1", "t-auto").await.unwrap();
        let tags = list_model_tags_in(&pool, "m1").await.unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].tag_id, "t-man");
        // The tag row itself stays; only the assignment goes.
        assert_eq!(tag_count(&pool).await, 2);
    }

    #[tokio::test]
    async fn suggestions_stay_apart_until_they_are_answered() {
        let pool = memory_pool().await;
        seed_library(&pool, "lib").await;
        for id in ["m1", "m2", "m3", "m4"] {
            seed_model(&pool, id, "lib").await;
        }
        sqlx::query("INSERT INTO tags (id, name) VALUES ('mini', 'Mini')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO model_tags (model_id, tag_id, source, confirmed) VALUES \
             ('m1', 'mini', 'manual', 1), ('m2', 'mini', 'auto-tier2', 0), \
             ('m3', 'mini', 'auto-tier2', 0), ('m4', 'mini', 'auto-tier2', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        async fn counts(pool: &SqlitePool) -> (i64, i64) {
            let count = |tags: Vec<TagCount>| tags.first().map_or(0, |t| t.count);
            (
                count(list_tags_in(pool, Some("lib"), true).await.unwrap()),
                count(list_tags_in(pool, Some("lib"), false).await.unwrap()),
            )
        }
        assert_eq!(counts(&pool).await, (1, 3));

        // Only the models named are answered for, and only their suggestions.
        let some = ["m1".to_string(), "m2".to_string()];
        answer_suggestion_in(&pool, &some, "mini", false)
            .await
            .unwrap();
        assert_eq!(counts(&pool).await, (1, 2));
        let rest = ["m3".to_string(), "m4".to_string()];
        answer_suggestion_in(&pool, &rest, "mini", true)
            .await
            .unwrap();
        assert_eq!(counts(&pool).await, (3, 0));
        let kept = list_model_tags_in(&pool, "m3").await.unwrap();
        assert_eq!(kept[0].source, "auto-tier2");
    }
}
