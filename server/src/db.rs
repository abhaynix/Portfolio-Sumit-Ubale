//! SQLite setup: connection pragmas and the embedded schema.

use std::{error::Error, fs, path::Path};

use rusqlite::Connection;

const PRAGMAS: &str = "
    PRAGMA journal_mode=WAL;
    PRAGMA synchronous=NORMAL;
    PRAGMA busy_timeout=5000;
    PRAGMA foreign_keys=ON;
";

const MIGRATIONS: &str = concat!(
    include_str!("../migrations/001_init.sql"),
    include_str!("../migrations/002_uploads.sql"),
    include_str!("../migrations/003_drive_files.sql"),
);

/// Opens the database at `path`, creating it and its directory if needed.
pub fn open(path: &Path) -> Result<Connection, Box<dyn Error>> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    init(&conn)?;
    Ok(conn)
}

/// Applies the pragmas, then the migrations as a single transaction.
pub fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(PRAGMAS)?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MIGRATIONS)?;
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(conn: &Connection, kind: &str) -> Vec<String> {
        conn.prepare(
            "SELECT name FROM sqlite_master
             WHERE type = ?1 AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .unwrap()
        .query_map([kind], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn migrations_run_cleanly_and_repeatedly() {
        let conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        init(&conn).unwrap();

        assert_eq!(
            names(&conn, "table"),
            ["albums", "drive_files", "jobs", "media", "uploads"]
        );
        assert_eq!(
            names(&conn, "index"),
            ["idx_media_album_order", "idx_media_drive_id"]
        );
    }

    #[test]
    fn deleting_an_album_deletes_its_media() {
        let conn = Connection::open_in_memory().unwrap();
        init(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO albums (id, slug, title, category, created_at)
                 VALUES ('a', 'haldi', 'Haldi', 'haldi', 0);
             INSERT INTO media (id, album_id, kind, thumb_key, display_key,
                                aspect_ratio, alt, created_at)
                 VALUES ('m', 'a', 'image', 't', 'd', '3/4', 'Haldi', 0);
             DELETE FROM albums;",
        )
        .unwrap();

        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM media", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn open_creates_the_directory_and_uses_wal() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let conn = open(&dir.join("nested/portfolio.db")).unwrap();

        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");

        drop(conn);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
