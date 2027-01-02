//! Turns one downloaded photo into the two stored WebP files.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use chrono::Utc;
use rusqlite::{TransactionBehavior, params};
use tokio::{process::Command, sync::Semaphore};
use uuid::Uuid;

use crate::{AppState, b2, cloudflare::purge_portfolio_cache, routes::admin_media::with_db};

/// Decoding is what costs memory, and the VPS has 4 GB for everything.
pub static DECODE_SEMAPHORE: Semaphore = Semaphore::const_new(2);

const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// A working directory that is removed however the job ends.
pub struct JobDir(PathBuf);

impl JobDir {
    pub fn create(root: &Path) -> io::Result<Self> {
        let path = root.join(Uuid::new_v4().to_string());
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for JobDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!("could not remove {}: {error}", self.0.display());
        }
    }
}

/// Removes job directories a previous process left behind.
pub fn sweep(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let removed = if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        if let Err(error) = removed {
            tracing::warn!("could not remove {}: {error}", path.display());
        }
    }
}

pub struct Rendered {
    pub thumb: Vec<u8>,
    pub display: Vec<u8>,
    pub aspect_ratio: String,
}

/// Runs a tool to completion and returns what it printed.
pub async fn run(mut command: Command, timeout: Duration) -> Result<Vec<u8>, String> {
    let name = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    command.stdin(Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| format!("{name} timed out"))?
        .map_err(|error| format!("cannot run {name}: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{name} failed: {}",
            stderr.lines().last().unwrap_or("no message")
        ));
    }
    Ok(output.stdout)
}

/// `vipsthumbnail` shrinks JPEGs while loading them, so the full-size pixels
/// are never held in memory.
async fn resize(
    vips: &Path,
    input: &Path,
    output: &Path,
    width: u32,
    quality: u32,
) -> Result<(), String> {
    let mut target = OsString::from(output);
    target.push(format!("[Q={quality},strip]"));
    let mut command = Command::new(vips);
    command
        .env("VIPS_CONCURRENCY", "1")
        .arg(input)
        // Bounds the width only, and `>` never enlarges.
        .arg(format!("--size={width}x10000000>"))
        // Converted before the embedded profile is stripped.
        .args(["-e", "srgb"])
        .arg("-o")
        .arg(target);
    run(command, TOOL_TIMEOUT).await.map(|_| ())
}

async fn dimension(vipsheader: &Path, file: &Path, field: &str) -> Result<u32, String> {
    let mut command = Command::new(vipsheader);
    command.args(["-f", field]).arg(file);
    let printed = run(command, TOOL_TIMEOUT).await?;
    String::from_utf8_lossy(&printed)
        .trim()
        .parse()
        .map_err(|_| format!("cannot read the image {field}"))
}

fn aspect_ratio(width: u32, height: u32) -> String {
    let (mut a, mut b) = (width, height);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    format!("{}/{}", width / a.max(1), height / a.max(1))
}

pub struct Tools {
    pub vipsthumbnail: PathBuf,
    pub vipsheader: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            vipsthumbnail: "vipsthumbnail".into(),
            vipsheader: "vipsheader".into(),
        }
    }
}

/// Writes both sizes into `dir`, at most two images at a time.
pub async fn render(tools: &Tools, input: &Path, dir: &Path) -> Result<Rendered, String> {
    let _permit = DECODE_SEMAPHORE
        .acquire()
        .await
        .map_err(|error| error.to_string())?;
    let (thumb, display) = (dir.join("thumb.webp"), dir.join("display.webp"));
    resize(&tools.vipsthumbnail, input, &thumb, 400, 78).await?;
    resize(&tools.vipsthumbnail, input, &display, 1600, 82).await?;
    // The exact ratio comes from the original; rounding would distort it. The
    // rendered file only says whether the camera's rotation turned it.
    let header = &tools.vipsheader;
    let mut width = dimension(header, input, "width").await?;
    let mut height = dimension(header, input, "height").await?;
    let turned =
        dimension(header, &display, "width").await? > dimension(header, &display, "height").await?;
    if turned != (width > height) {
        (width, height) = (height, width);
    }
    let read = |path: &Path| fs::read(path).map_err(|error| error.to_string());
    Ok(Rendered {
        thumb: read(&thumb)?,
        display: read(&display)?,
        aspect_ratio: aspect_ratio(width, height),
    })
}

pub struct Target {
    pub album_id: String,
    pub album_slug: String,
    pub alt: String,
    pub drive_file_id: String,
    pub size: i64,
    pub mod_time: String,
}

enum Reserved {
    Yes,
    OverQuota,
    NoAlbum,
}

/// Uploads both files and records the photo. The space is reserved first, in
/// the same table as browser uploads, so a crash leaves objects that the usual
/// sweep removes.
pub async fn store(state: &AppState, target: Target, image: Rendered) -> Result<(), String> {
    let b2 = state.b2.clone().ok_or("B2 is not configured")?;
    let key = |area| b2::new_key(area, &target.album_slug, "webp").ok_or("invalid album slug");
    let (thumb_key, display_key) = (key("thumbs")?, key("display")?);
    let id = Uuid::new_v4().to_string();
    let limit = state.soft_limit_bytes;
    let sizes = (image.thumb.len() as i64, image.display.len() as i64);

    let reservation = {
        let (id, album, thumb, display) = (
            id.clone(),
            target.album_id.clone(),
            thumb_key.clone(),
            display_key.clone(),
        );
        let (ratio, alt) = (image.aspect_ratio.clone(), target.alt.clone());
        with_db(state, move |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let used: i64 = tx.query_row(
                "SELECT (SELECT COALESCE(SUM(bytes_stored), 0) FROM media)
                      + (SELECT COALESCE(SUM(thumb_bytes + display_bytes), 0) FROM uploads)",
                [],
                |row| row.get(0),
            )?;
            if (used.max(0) as u64).saturating_add((sizes.0 + sizes.1) as u64) > limit {
                return Ok(Reserved::OverQuota);
            }
            let now = Utc::now().timestamp();
            let inserted = tx.execute(
                "INSERT INTO uploads (id, album_id, kind, thumb_key, display_key,
                                      thumb_bytes, display_bytes, aspect_ratio, alt,
                                      created_at, expires_at)
                 SELECT ?1, id, 'image', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9 + 3600
                 FROM albums WHERE id = ?2",
                params![id, album, thumb, display, sizes.0, sizes.1, ratio, alt, now],
            )?;
            tx.commit()?;
            Ok(if inserted == 1 {
                Reserved::Yes
            } else {
                Reserved::NoAlbum
            })
        })
        .await
        .map_err(|error| error.message().to_owned())?
    };
    match reservation {
        Reserved::Yes => {}
        Reserved::OverQuota => return Err("storage soft limit reached".to_owned()),
        Reserved::NoAlbum => return Err("the album was deleted".to_owned()),
    }

    for (key, bytes) in [(&thumb_key, image.thumb), (&display_key, image.display)] {
        b2.put(key, "image/webp", bytes)
            .await
            .map_err(|error| error.to_string())?;
    }

    with_db(state, move |conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO media (id, album_id, kind, thumb_key, display_key, bytes_stored,
                                aspect_ratio, alt, drive_file_id, created_at)
             SELECT u.id, u.album_id, u.kind, u.thumb_key, u.display_key,
                    u.thumb_bytes + u.display_bytes, u.aspect_ratio, u.alt, ?2, ?3
             FROM uploads u JOIN albums a ON a.id = u.album_id WHERE u.id = ?1",
            params![id, target.drive_file_id, Utc::now().timestamp()],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO drive_files (drive_file_id, size, mod_time, media_id, album_id)
             SELECT ?2, ?3, ?4, id, album_id FROM media WHERE id = ?1",
            params![id, target.drive_file_id, target.size, target.mod_time],
        )?;
        tx.execute("DELETE FROM uploads WHERE id = ?1", [&id])?;
        tx.commit()
    })
    .await
    .map_err(|error| error.message().to_owned())?;

    purge_portfolio_cache(state.cloudflare.clone());
    Ok(())
}

#[cfg(test)]
#[path = "ingest_tests.rs"]
mod tests;
