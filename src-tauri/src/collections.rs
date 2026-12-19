//! Tauri commands for smart collections (saved searches).
//!
//! A smart collection is a named, reusable filter preset. The `query` column
//! holds an opaque string owned by the frontend (it JSON-encodes the text query
//! plus any selected tag); the backend treats it as a blob and never parses it,
//! so the search vocabulary can grow without a schema change.

use crate::error::{AppError, AppResult};
use crate::AppState;
use serde::Serialize;
use sqlx::SqlitePool;
use tauri::State;
use uuid::Uuid;

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SmartCollection {
    pub id: String,
    pub name: String,
    pub query: String,
    pub icon: Option<String>,
    pub created_at: String,
}

/// List saved collections, newest first.
#[tauri::command]
pub async fn list_collections(state: State<'_, AppState>) -> AppResult<Vec<SmartCollection>> {
    let db = state.db.lock().await;
    list_collections_in(&db.pool).await
}

async fn list_collections_in(pool: &SqlitePool) -> AppResult<Vec<SmartCollection>> {
    let rows = sqlx::query_as::<_, SmartCollection>(
        "SELECT id, name, query, icon, created_at FROM smart_collections \
         ORDER BY created_at DESC, name COLLATE NOCASE ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Persist the current search as a named collection. Returns the new row.
#[tauri::command]
pub async fn create_collection(
    state: State<'_, AppState>,
    name: String,
    query: String,
    icon: Option<String>,
) -> AppResult<SmartCollection> {
    let db = state.db.lock().await;
    create_collection_in(&db.pool, &name, &query, icon.as_deref()).await
}

async fn create_collection_in(
    pool: &SqlitePool,
    name: &str,
    query: &str,
    icon: Option<&str>,
) -> AppResult<SmartCollection> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Collection name is required".into()));
    }

    let id = Uuid::new_v4().to_string();
    sqlx::query("INSERT INTO smart_collections (id, name, query, icon) VALUES (?, ?, ?, ?)")
        .bind(&id)
        .bind(trimmed)
        .bind(query)
        .bind(icon)
        .execute(pool)
        .await?;

    // Read back so the returned row carries the DB-assigned created_at.
    let row = sqlx::query_as::<_, SmartCollection>(
        "SELECT id, name, query, icon, created_at FROM smart_collections WHERE id = ?",
    )
    .bind(&id)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

/// Delete a saved collection by id.
#[tauri::command]
pub async fn delete_collection(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let db = state.db.lock().await;
    delete_collection_in(&db.pool, &id).await
}

async fn delete_collection_in(pool: &SqlitePool, id: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM smart_collections WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memory_pool;

    #[tokio::test]
    async fn create_trims_name_and_reads_back_the_row() {
        let pool = memory_pool().await;
        let created =
            create_collection_in(&pool, "  Brackets  ", r#"{"q":"bracket"}"#, Some("star"))
                .await
                .unwrap();
        assert_eq!(created.name, "Brackets");
        assert_eq!(created.query, r#"{"q":"bracket"}"#);
        assert_eq!(created.icon.as_deref(), Some("star"));
        assert!(!created.created_at.is_empty());

        let all = list_collections_in(&pool).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, created.id);
    }

    #[tokio::test]
    async fn create_rejects_a_blank_name() {
        let pool = memory_pool().await;
        let err = create_collection_in(&pool, "   ", "{}", None)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)));
        assert!(list_collections_in(&pool).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn query_is_stored_verbatim() {
        let pool = memory_pool().await;
        let raw = "not json at all \u{1F600} '; DROP TABLE x; --";
        let created = create_collection_in(&pool, "odd", raw, None).await.unwrap();
        assert_eq!(created.query, raw);
        assert_eq!(created.icon, None);
    }

    #[tokio::test]
    async fn delete_removes_only_that_collection() {
        let pool = memory_pool().await;
        let a = create_collection_in(&pool, "A", "{}", None).await.unwrap();
        let b = create_collection_in(&pool, "B", "{}", None).await.unwrap();

        delete_collection_in(&pool, &a.id).await.unwrap();
        let left = list_collections_in(&pool).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, b.id);

        // Deleting an id that no longer exists is not an error.
        delete_collection_in(&pool, &a.id).await.unwrap();
    }
}
