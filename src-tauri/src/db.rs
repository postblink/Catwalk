use crate::error::AppResult;
use sqlx::migrate::Migration;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::path::Path;
use std::str::FromStr;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub struct Db {
    pub pool: SqlitePool,
}

impl Db {
    pub async fn open(path: &Path) -> AppResult<Self> {
        let url = format!("sqlite://{}", path.display());
        let options = SqliteConnectOptions::from_str(&url)?
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;

        back_up_before_upgrade(&pool, path).await;
        accept_other_line_endings(&pool).await;
        if let Err(e) = MIGRATOR.run(&pool).await {
            // Let go of the file, so it can be moved out of the way.
            close(&pool).await;
            return Err(e.into());
        }

        Ok(Self { pool })
    }
}

/// Close every connection, so the file can be copied, moved or replaced.
///
/// `Pool::close` alone isn't enough: it can return while a connection that was
/// just handed back is still closing. That one would go on to write to, and
/// tidy up after, whatever file has taken the database's place by then.
pub async fn close(pool: &SqlitePool) {
    pool.close().await;
    // Only counts down once a connection is really closed. Bounded, so that a
    // stuck one can't hang the window.
    for _ in 0..500 {
        if pool.size() == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tracing::warn!("{} database connection(s) are still open", pool.size());
}

/// Let a database made on one system open on another.
///
/// Each schema change is recorded with a checksum of its SQL file. Git checks
/// those files out with CRLF line endings on Windows and LF elsewhere, so the
/// same change gets two checksums, and sqlx would refuse a library moved from
/// Windows to a Mac. v0.1.0 shipped that way, so the files can't just be
/// pinned to one style.
async fn accept_other_line_endings(pool: &SqlitePool) {
    for ours in MIGRATOR.iter() {
        let lf = ours.sql.replace("\r\n", "\n");
        let crlf = lf.replace('\n', "\r\n");
        for sql in [lf, crlf] {
            let theirs = Migration::new(
                ours.version,
                ours.description.clone(),
                ours.migration_type,
                sql.into(),
                ours.no_tx,
            );
            if theirs.checksum == ours.checksum {
                continue;
            }
            // Fails on a brand new database, which has nothing recorded yet.
            sqlx::query(
                "UPDATE _sqlx_migrations SET checksum = ? WHERE version = ? AND checksum = ?",
            )
            .bind(ours.checksum.to_vec())
            .bind(ours.version)
            .bind(theirs.checksum.to_vec())
            .execute(pool)
            .await
            .ok();
        }
    }
}

/// Copy the database next to itself before a newer schema is applied, as
/// `catwalk.db.before-v<schema>`. A failed copy is logged rather than blocking
/// startup: each migration is a transaction, so it can't half-apply.
async fn back_up_before_upgrade(pool: &SqlitePool, path: &Path) {
    let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
    // Errors on a brand new database, which has nothing to back up.
    let applied: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(pool)
        .await
        .unwrap_or(None);
    if !applied.is_some_and(|version| version < latest) {
        return;
    }

    let mut dest = path.as_os_str().to_owned();
    dest.push(format!(".before-v{latest}"));
    let mut temp = dest.clone();
    temp.push(".tmp");
    // VACUUM INTO refuses to overwrite, and a leftover copy would be partial.
    std::fs::remove_file(&temp).ok();
    let copied = sqlx::query("VACUUM INTO ?")
        .bind(temp.to_string_lossy().into_owned())
        .execute(pool)
        .await;
    match copied {
        Ok(_) => {
            if let Err(e) = std::fs::rename(&temp, &dest) {
                tracing::error!("failed to keep the pre-upgrade backup: {e}");
            }
        }
        Err(e) => tracing::error!("failed to back up before upgrading: {e}"),
    }
}

/// An empty, fully migrated in-memory database for unit tests.
///
/// One connection that never expires, because each SQLite `:memory:`
/// connection is its own database.
#[cfg(test)]
pub(crate) async fn memory_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("valid sqlite url")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .min_connections(1)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await
        .expect("open in-memory sqlite");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    pool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn upgrade_keeps_data_and_leaves_a_backup() {
        let dir = std::env::temp_dir().join(format!("catwalk-upgrade-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("catwalk.db");
        let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap();
        let backup = dir.join(format!("catwalk.db.before-v{latest}"));

        // A database as v0.1.0 left it: only the first migration applied.
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let old = SqlitePoolOptions::new()
            .connect_with(options)
            .await
            .unwrap();
        let first = sqlx::migrate::Migrator {
            migrations: MIGRATOR
                .iter()
                .filter(|m| m.version == 1)
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            ..sqlx::migrate::Migrator::DEFAULT
        };
        first.run(&old).await.unwrap();
        sqlx::query("INSERT INTO libraries (id, name, root_path) VALUES ('l', 'Old', '/old')")
            .execute(&old)
            .await
            .unwrap();
        close(&old).await;

        let db = Db::open(&path).await.unwrap();
        let name: String = sqlx::query_scalar("SELECT name FROM libraries")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        assert_eq!(name, "Old");
        close(&db.pool).await;

        let copy = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&backup))
            .await
            .unwrap();
        let (name, version): (String, i64) = sqlx::query_as(
            "SELECT name, (SELECT MAX(version) FROM _sqlx_migrations) FROM libraries",
        )
        .fetch_one(&copy)
        .await
        .unwrap();
        assert_eq!((name.as_str(), version), ("Old", 1));
        close(&copy).await;

        // Nothing to upgrade the second time, and none for a new database.
        std::fs::remove_file(&backup).unwrap();
        close(&Db::open(&path).await.unwrap().pool).await;
        assert!(!backup.exists());
        let fresh = dir.join("fresh.db");
        close(&Db::open(&fresh).await.unwrap().pool).await;
        assert!(!dir.join(format!("fresh.db.before-v{latest}")).exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[tokio::test]
    async fn opens_a_database_made_on_another_system() {
        let dir = std::env::temp_dir().join(format!("catwalk-eol-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("catwalk.db");
        let db = Db::open(&path).await.unwrap();

        // Record the checksum a build with the other line endings would have.
        let first = MIGRATOR.iter().next().unwrap();
        let other = if first.sql.contains("\r\n") {
            first.sql.replace("\r\n", "\n")
        } else {
            first.sql.replace('\n', "\r\n")
        };
        let checksum = Migration::new(
            first.version,
            first.description.clone(),
            first.migration_type,
            other.into(),
            first.no_tx,
        )
        .checksum;
        assert_ne!(checksum, first.checksum);
        let record = |checksum: Vec<u8>| {
            sqlx::query("UPDATE _sqlx_migrations SET checksum = ? WHERE version = 1").bind(checksum)
        };
        record(checksum.to_vec()).execute(&db.pool).await.unwrap();
        close(&db.pool).await;

        let db = Db::open(&path).await.unwrap();

        // A schema that really is different is still refused.
        record(vec![0; 48]).execute(&db.pool).await.unwrap();
        close(&db.pool).await;
        assert!(Db::open(&path).await.is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
