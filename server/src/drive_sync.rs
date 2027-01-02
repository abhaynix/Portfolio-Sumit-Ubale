//! Imports photos from Google Drive with rclone, one file at a time.
//!
//! `<root>/public/<category>/…` becomes the public album `<category>`;
//! `<root>/clients/<slug>/…` becomes an unlisted album that expires.

use std::{
    collections::{BTreeMap, HashSet},
    env,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use uuid::Uuid;

use crate::{
    AppState,
    ingest::{self, JobDir, Target, Tools},
    routes::admin_media::{ApiError, ApiResult, remove_media, sweep_expired_uploads, with_db},
};

const CLIENT_DAYS: i64 = 30;
const MAX_FILE_BYTES: i64 = 100 * 1024 * 1024;
const LIST_TIMEOUT: Duration = Duration::from_secs(300);
const COPY_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Entry {
    path: String,
    size: i64,
    #[serde(default)]
    mod_time: String,
    #[serde(rename = "ID")]
    id: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Public,
    Clients,
}

/// The album a Drive path belongs to.
struct Folder {
    section: Section,
    /// As named in Drive, e.g. `public/Haldi`.
    path: String,
    slug: String,
}

fn folder(path: &str) -> Option<Folder> {
    let mut parts = path.split('/');
    let (top, name) = (parts.next()?, parts.next()?);
    parts.next()?; // A file must be inside the folder.
    let section = match top {
        "public" => Section::Public,
        "clients" => Section::Clients,
        _ => return None,
    };
    let slug = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    Some(Folder {
        section,
        path: format!("{top}/{name}"),
        slug,
    })
}

fn supported(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        ["jpg", "jpeg", "png", "webp"]
            .iter()
            .any(|allowed| extension.eq_ignore_ascii_case(allowed))
    })
}

#[derive(Clone, Serialize)]
struct Failure {
    path: String,
    reason: String,
}

#[derive(Default)]
struct Progress {
    started_at: Option<i64>,
    finished_at: Option<i64>,
    error: Option<String>,
    imported: usize,
    failures: Vec<Failure>,
    /// What the last complete run saw in Drive.
    listing: Vec<Entry>,
}

pub struct Drive {
    rclone: PathBuf,
    config: PathBuf,
    root: String,
    work: PathBuf,
    tools: Tools,
    running: AtomicBool,
    progress: Mutex<Progress>,
}

impl Drive {
    pub fn new(rclone: PathBuf, config: PathBuf, root: &str, work: PathBuf) -> Self {
        Self {
            rclone,
            config,
            root: root.trim_matches('/').to_owned(),
            work,
            tools: Tools::default(),
            running: AtomicBool::new(false),
            progress: Mutex::default(),
        }
    }

    /// `None` until `DRIVE_PUBLISH_ROOT` names a folder.
    pub fn from_env(work: PathBuf) -> Option<Arc<Self>> {
        let setting = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let config = setting("RCLONE_CONFIG").unwrap_or_else(|| "/data/rclone.conf".to_owned());
        Some(Arc::new(Self::new(
            "rclone".into(),
            config.into(),
            &setting("DRIVE_PUBLISH_ROOT")?,
            work,
        )))
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.rclone);
        command.arg("--config").arg(&self.config);
        command
    }

    fn remote(&self, path: &str) -> String {
        if path.is_empty() {
            format!("gdrive:{}", self.root)
        } else {
            format!("gdrive:{}/{path}", self.root)
        }
    }

    async fn list(&self) -> Result<Vec<Entry>, String> {
        let mut command = self.command();
        command
            .args(["lsjson", "--recursive", "--files-only"])
            .arg(self.remote(""));
        let printed = ingest::run(command, LIST_TIMEOUT).await?;
        serde_json::from_slice(&printed).map_err(|error| format!("unreadable listing: {error}"))
    }

    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// Finds or creates the album for a folder. A client folder must never feed a
/// public album, nor the other way round.
async fn album(state: &AppState, folder: &Folder) -> Result<(String, String), String> {
    if !crate::b2::is_valid_slug(&folder.slug) {
        return Err("folder name must be letters, digits, spaces or hyphens".to_owned());
    }
    let (section, slug) = (folder.section, folder.slug.clone());
    let title = folder
        .path
        .split_once('/')
        .map_or(slug.clone(), |(_, name)| name.to_owned());
    let found = with_db(state, move |conn| {
        let now = Utc::now().timestamp();
        let (visibility, category, expires) = match section {
            Section::Public => ("public", slug.as_str(), None),
            Section::Clients => ("unlisted", "clients", Some(now + CLIENT_DAYS * 86_400)),
        };
        conn.execute(
            "INSERT INTO albums (id, slug, title, category, visibility, expires_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (slug) DO NOTHING",
            params![
                Uuid::new_v4().to_string(),
                slug,
                title,
                category,
                visibility,
                expires,
                now
            ],
        )?;
        conn.query_row(
            "SELECT id, slug, visibility FROM albums WHERE slug = ?1",
            [&slug],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
    })
    .await
    .map_err(|error| error.message().to_owned())?;

    let (id, slug, visibility) = found;
    if (visibility == "public") != (folder.section == Section::Public) {
        return Err(format!(
            "album \"{slug}\" already exists with visibility {visibility}"
        ));
    }
    Ok((id, slug))
}

/// What is already known about a Drive file.
enum Known {
    New,
    Unchanged,
    /// Imported, then deleted in the admin panel.
    Removed,
    Changed(String),
}

async fn known(state: &AppState, id: String, size: i64, mod_time: String) -> ApiResult<Known> {
    with_db(state, move |conn| {
        let row = conn
            .query_row(
                "SELECT d.size, d.mod_time, m.id FROM drive_files d
                 LEFT JOIN media m ON m.id = d.media_id WHERE d.drive_file_id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(match row {
            None => Known::New,
            Some((_, _, None)) => Known::Removed,
            Some((old_size, old_time, Some(media))) => {
                if old_size == size && old_time == mod_time {
                    Known::Unchanged
                } else {
                    Known::Changed(media)
                }
            }
        })
    })
    .await
}

/// Imports one file. `Ok(false)` means there was nothing to do.
async fn import(
    state: &AppState,
    drive: &Drive,
    entry: &Entry,
    folder: &Folder,
) -> Result<bool, String> {
    let id = entry.id.clone().ok_or("Drive gave no file id")?;
    let replaced = match known(state, id.clone(), entry.size, entry.mod_time.clone())
        .await
        .map_err(|error| error.message().to_owned())?
    {
        Known::New => None,
        Known::Changed(media) => Some(media),
        Known::Unchanged | Known::Removed => return Ok(false),
    };
    if !supported(&entry.path) {
        return Err("not a JPEG, PNG or WebP photo".to_owned());
    }
    if !(0..=MAX_FILE_BYTES).contains(&entry.size) {
        return Err("larger than 100 MB".to_owned());
    }
    let (album_id, album_slug) = album(state, folder).await?;

    let job = JobDir::create(&drive.work).map_err(|error| error.to_string())?;
    // A fixed local name: Drive names never become paths here.
    let input = job.path().join("input");
    let mut copy = drive.command();
    copy.arg("copyto")
        .arg(drive.remote(&entry.path))
        .arg(&input);
    ingest::run(copy, COPY_TIMEOUT).await?;
    let image = ingest::render(&drive.tools, &input, job.path()).await?;

    let name = entry.path.rsplit('/').next().unwrap_or_default();
    let name = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let alt = format!("{} – {name}", folder.slug.replace('-', " "));
    let target = Target {
        album_id,
        album_slug,
        alt: alt.chars().take(120).collect(),
        drive_file_id: id,
        size: entry.size,
        mod_time: entry.mod_time.clone(),
    };
    ingest::store(state, target, image).await?;
    if let Some(old) = replaced
        && let Err(error) = remove_media(state, old).await
    {
        tracing::warn!("could not remove the replaced photo: {}", error.message());
    }
    Ok(true)
}

async fn sync(state: &AppState, drive: &Drive) {
    *drive.progress() = Progress {
        started_at: Some(Utc::now().timestamp()),
        ..Progress::default()
    };
    if let Some(b2) = state.b2.as_deref()
        && let Err(error) = sweep_expired_uploads(state, b2).await
    {
        tracing::warn!("could not clean up expired uploads: {}", error.message());
    }

    match drive.list().await {
        Err(error) => {
            tracing::error!("Drive sync failed: {error}");
            drive.progress().error = Some(error);
        }
        Ok(listing) => {
            let mut paths = HashSet::new();
            let twice: HashSet<&str> = listing
                .iter()
                .map(|entry| entry.path.as_str())
                .filter(|path| !paths.insert(*path))
                .collect();
            for entry in &listing {
                let Some(folder) = folder(&entry.path) else {
                    continue;
                };
                let result = if twice.contains(entry.path.as_str()) {
                    // copyto picks by name, so it could fetch the wrong one.
                    Err("two Drive files have this name".to_owned())
                } else {
                    import(state, drive, entry, &folder).await
                };
                match result {
                    Ok(true) => drive.progress().imported += 1,
                    Ok(false) => {}
                    Err(reason) => {
                        tracing::warn!("{}: {reason}", entry.path);
                        drive.progress().failures.push(Failure {
                            path: entry.path.clone(),
                            reason,
                        });
                    }
                }
            }
            drive.progress().listing = listing;
        }
    }
    drive.progress().finished_at = Some(Utc::now().timestamp());
}

/// Clears the flag however the run ends, panics included.
struct Running(Arc<Drive>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/drive/sync", post(start))
        .route("/drive/status", get(status))
}

async fn start(State(state): State<AppState>) -> ApiResult<StatusCode> {
    let unavailable = |what| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, what);
    let drive = state
        .drive
        .clone()
        .ok_or_else(|| unavailable("Google Drive is not configured"))?;
    if state.b2.is_none() {
        return Err(unavailable("B2 is not configured"));
    }
    if drive.running.swap(true, Ordering::SeqCst) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "a sync is already running",
        ));
    }
    let running = Running(drive);
    tokio::spawn(async move { sync(&state, &running.0).await });
    Ok(StatusCode::ACCEPTED)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderStatus {
    path: String,
    total: usize,
    synced: usize,
    safe_to_delete: bool,
    note: &'static str,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    configured: bool,
    running: bool,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    error: Option<String>,
    imported: usize,
    failures: Vec<Failure>,
    folders: Vec<FolderStatus>,
}

async fn status(State(state): State<AppState>) -> ApiResult<Json<Status>> {
    let Some(drive) = state.drive.clone() else {
        return Ok(Json(Status::default()));
    };
    let (mut status, listing) = {
        let progress = drive.progress();
        let status = Status {
            configured: true,
            running: drive.running.load(Ordering::SeqCst),
            started_at: progress.started_at,
            finished_at: progress.finished_at,
            error: progress.error.clone(),
            imported: progress.imported,
            failures: progress.failures.clone(),
            folders: vec![],
        };
        (status, progress.listing.clone())
    };

    // Checked against the database now, so later deletions are reflected.
    status.folders = with_db(&state, move |conn| {
        let mut folders: BTreeMap<String, (Folder, usize, usize)> = BTreeMap::new();
        let mut present = conn.prepare(
            "SELECT 1 FROM drive_files d JOIN media m ON m.id = d.media_id
             JOIN albums a ON a.id = m.album_id
             WHERE d.drive_file_id = ?1 AND d.size = ?2 AND d.mod_time = ?3 AND a.slug = ?4
               AND (a.visibility = 'public') = ?5",
        )?;
        for entry in &listing {
            let Some(folder) = folder(&entry.path) else {
                continue;
            };
            let synced = present.exists(params![
                entry.id,
                entry.size,
                entry.mod_time,
                folder.slug,
                folder.section == Section::Public
            ])?;
            let counts = folders.entry(folder.path.clone()).or_insert((folder, 0, 0));
            counts.1 += 1;
            counts.2 += usize::from(synced);
        }
        let now = Utc::now().timestamp();
        folders
            .into_values()
            .map(|(folder, total, synced)| {
                let complete = synced == total;
                // The client's full-resolution download is the Drive folder.
                let expired = folder.section == Section::Public
                    || conn
                        .query_row(
                            "SELECT expires_at <= ?2 FROM albums WHERE slug = ?1",
                            params![folder.slug, now],
                            |row| row.get::<_, Option<bool>>(0),
                        )
                        .optional()?
                        .flatten()
                        .unwrap_or(false);
                Ok(FolderStatus {
                    path: folder.path,
                    total,
                    synced,
                    safe_to_delete: complete && expired,
                    note: if !complete {
                        "not everything here is on the site"
                    } else if !expired {
                        "keep: the client's download window is open"
                    } else {
                        "web copies only are stored; keep originals elsewhere"
                    },
                })
            })
            .collect()
    })
    .await?;
    Ok(Json(status))
}

#[cfg(test)]
#[path = "drive_sync_tests.rs"]
mod tests;
