//! Daily copy of the database to a private B2 bucket.

use std::{
    env,
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::Utc;
use flate2::{Compression, write::GzEncoder};
use rusqlite::{Connection, OpenFlags};

use crate::b2::B2;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Backup {
    pub bucket: B2,
    pub db_path: PathBuf,
    pub tmp: PathBuf,
}

/// Removes `backup.db*` whether or not the upload worked.
struct Cleanup<'a>(&'a Path);

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        for name in ["backup.db", "backup.db.gz", "backup.db-journal"] {
            let _ = fs::remove_file(self.0.join(name));
        }
    }
}

/// A consistent snapshot, taken on its own connection so the site keeps
/// serving, then compressed.
fn snapshot(db_path: &Path, tmp: &Path) -> Result<Vec<u8>, String> {
    let (db, gz) = (tmp.join("backup.db"), tmp.join("backup.db.gz"));
    // VACUUM INTO refuses to overwrite a file left by a crash.
    let _ = fs::remove_file(&db);
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|error| error.to_string())?;
    conn.execute("VACUUM INTO ?1", [db.to_string_lossy()])
        .map_err(|error| error.to_string())?;

    let compress = || -> io::Result<Vec<u8>> {
        let mut encoder = GzEncoder::new(File::create(&gz)?, Compression::default());
        io::copy(&mut File::open(&db)?, &mut encoder)?;
        encoder.finish()?;
        fs::read(&gz)
    };
    compress().map_err(|error| error.to_string())
}

impl Backup {
    pub async fn run_once(&self) -> Result<String, String> {
        let _cleanup = Cleanup(&self.tmp);
        let (db_path, tmp) = (self.db_path.clone(), self.tmp.clone());
        let bytes = tokio::task::spawn_blocking(move || snapshot(&db_path, &tmp))
            .await
            .map_err(|error| error.to_string())??;
        let key = format!("_backups/portfolio-{}.db.gz", Utc::now().format("%Y-%m-%d"));
        self.bucket
            .put_private(&key, "application/gzip", bytes)
            .await
            .map_err(|error| error.to_string())?;
        Ok(key)
    }

    /// Runs shortly after start, then every 24 hours.
    pub async fn run_daily(self) {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            match self.run_once().await {
                Ok(key) => tracing::info!("database backed up to {key}"),
                Err(error) => tracing::error!("database backup failed: {error}"),
            }
            tokio::time::sleep(DAY).await;
        }
    }

    /// `None` without `B2_BACKUP_BUCKET`. The media bucket is public, so
    /// using it for backups is refused.
    pub fn from_env(db_path: &Path) -> Result<Option<Self>, String> {
        let setting = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let Some(bucket) = setting("B2_BACKUP_BUCKET") else {
            return Ok(None);
        };
        if setting("B2_BUCKET").as_deref() == Some(bucket.as_str()) {
            return Err("B2_BACKUP_BUCKET must be a separate, private bucket".to_owned());
        }
        let required = |name: &str| setting(name).ok_or_else(|| format!("{name} is not set"));
        let either = |own: &str, shared: &str| setting(own).map_or_else(|| required(shared), Ok);
        let client = B2::new(
            &required("B2_ENDPOINT")?,
            &required("B2_REGION")?,
            &bucket,
            &either("B2_BACKUP_KEY_ID", "B2_KEY_ID")?,
            &either("B2_BACKUP_APP_KEY", "B2_APP_KEY")?,
        )
        .map_err(|error| error.to_string())?;
        Ok(Some(Self {
            bucket: client,
            db_path: db_path.to_owned(),
            tmp: "/tmp".into(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Read, sync::Arc};

    use axum::{Router, body::Bytes, extract::Request};
    use flate2::read::GzDecoder;

    use super::*;

    #[tokio::test]
    async fn uploads_a_restorable_snapshot_and_cleans_up() {
        let received = Arc::new(std::sync::Mutex::new((String::new(), Vec::new())));
        let store = received.clone();
        let app = Router::<()>::new().fallback(move |request: Request| {
            let store = store.clone();
            async move {
                let path = request.uri().path().to_owned();
                let body: Bytes = axum::body::to_bytes(request.into_body(), 1 << 20)
                    .await
                    .unwrap();
                *store.lock().unwrap() = (path, body.to_vec());
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let tmp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let conn = crate::db::open(&tmp.join("live.db")).unwrap();
        conn.execute_batch(
            "INSERT INTO albums (id, slug, title, category, created_at)
             VALUES ('a', 'haldi', 'Haldi', 'haldi', 0)",
        )
        .unwrap();

        let backup = Backup {
            bucket: crate::b2::test_client(&url),
            db_path: tmp.join("live.db"),
            tmp: tmp.clone(),
        };
        let key = backup.run_once().await.unwrap();

        let (path, body) = received.lock().unwrap().clone();
        assert!(key.starts_with("_backups/portfolio-") && key.ends_with(".db.gz"));
        assert_eq!(path, format!("/bucket/{key}"));
        let mut restored = Vec::new();
        GzDecoder::new(&body[..])
            .read_to_end(&mut restored)
            .unwrap();
        fs::write(tmp.join("restored.db"), restored).unwrap();
        let slug: String = Connection::open(tmp.join("restored.db"))
            .unwrap()
            .query_row("SELECT slug FROM albums", [], |row| row.get(0))
            .unwrap();
        assert_eq!(slug, "haldi");
        assert!(!tmp.join("backup.db").exists() && !tmp.join("backup.db.gz").exists());

        drop(conn);
        fs::remove_dir_all(tmp).unwrap();
    }
}
