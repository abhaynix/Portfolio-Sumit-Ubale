//! Admin API for albums, media and storage use.

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AppState,
    b2::{self, B2, B2Error},
    cloudflare::purge_portfolio_cache,
};

/// 10 GiB, and the point (8 GiB) from which the admin panel should warn.
const FREE_TIER_BYTES: u64 = 10_737_418_240;
const WARNING_BYTES: u64 = 8_589_934_592;

/// Decimal, so it stays under the free 10 GB however a GB is counted.
pub const DEFAULT_SOFT_LIMIT_BYTES: u64 = 9_500_000_000;

/// How long an upload has to be committed. Longer than the URL lives, because
/// a large video that started in time may finish well after it.
const RESERVATION_SECS: i64 = 3600;

/// Expired uploads cleaned up per presign request.
const SWEEP_BATCH: u32 = 50;

/// How long the preview URLs in a media listing work.
const PREVIEW_URL_SECS: u64 = 3600;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/albums", post(create_album).get(list_albums))
        .route("/albums/{id}", delete(delete_album))
        .route("/media", get(list_media))
        .route("/media/presign", post(presign))
        .route("/media/commit", post(commit))
        .route("/media/{id}", delete(delete_media))
        .route("/storage", get(storage))
}

struct ApiError(StatusCode, String);

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self(status, message.into())
    }

    fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("{what} not found"))
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        tracing::error!("{error}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

impl From<B2Error> for ApiError {
    fn from(error: B2Error) -> Self {
        tracing::error!("{error}");
        Self::new(StatusCode::BAD_GATEWAY, "storage request failed")
    }
}

type ApiResult<T> = Result<T, ApiError>;

/// Runs SQLite work off the async workers.
async fn with_db<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
) -> ApiResult<T> {
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || {
        let mut conn = db.lock().map_err(ApiError::internal)?;
        work(&mut conn).map_err(ApiError::internal)
    })
    .await
    .map_err(ApiError::internal)?
}

fn storage_client(state: &AppState) -> ApiResult<&B2> {
    state
        .b2
        .as_deref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "B2 is not configured"))
}

// ---------------------------------------------------------------- albums

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewAlbum {
    slug: String,
    title: String,
    category: String,
    visibility: Option<String>,
    #[serde(alias = "drive_download_url")]
    drive_download_url: Option<String>,
    #[serde(alias = "expires_at")]
    expires_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Album {
    id: String,
    slug: String,
    title: String,
    category: String,
    visibility: String,
    drive_download_url: Option<String>,
    expires_at: Option<i64>,
    sort_order: i64,
    created_at: i64,
}

impl Album {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            slug: row.get("slug")?,
            title: row.get("title")?,
            category: row.get("category")?,
            visibility: row.get("visibility")?,
            drive_download_url: row.get("drive_download_url")?,
            expires_at: row.get("expires_at")?,
            sort_order: row.get("sort_order")?,
            created_at: row.get("created_at")?,
        })
    }
}

async fn create_album(
    State(state): State<AppState>,
    Json(new): Json<NewAlbum>,
) -> ApiResult<(StatusCode, Json<Album>)> {
    let visibility = new.visibility.unwrap_or_else(|| "public".to_owned());
    if !b2::is_valid_slug(&new.slug) {
        return Err(ApiError::bad_request(
            "slug must be 1-64 lowercase letters, digits or inner hyphens",
        ));
    }
    if new.title.trim().is_empty() || new.category.trim().is_empty() {
        return Err(ApiError::bad_request("title and category are required"));
    }
    if !matches!(visibility.as_str(), "public" | "unlisted" | "private") {
        return Err(ApiError::bad_request(
            "visibility must be public, unlisted or private",
        ));
    }
    if new
        .drive_download_url
        .as_deref()
        .is_some_and(|url| !url.starts_with("https://"))
    {
        return Err(ApiError::bad_request("driveDownloadUrl must be https"));
    }

    let album = Album {
        id: Uuid::new_v4().to_string(),
        slug: new.slug,
        title: new.title,
        category: new.category,
        visibility,
        drive_download_url: new.drive_download_url,
        expires_at: new.expires_at,
        sort_order: 0,
        created_at: Utc::now().timestamp(),
    };

    let (album, inserted) = with_db(&state, move |conn| {
        let inserted = conn.execute(
            "INSERT INTO albums (id, slug, title, category, visibility,
                                 drive_download_url, expires_at, sort_order, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (slug) DO NOTHING",
            params![
                album.id,
                album.slug,
                album.title,
                album.category,
                album.visibility,
                album.drive_download_url,
                album.expires_at,
                album.sort_order,
                album.created_at
            ],
        )?;
        Ok((album, inserted))
    })
    .await?;

    if inserted == 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, "slug already exists"));
    }
    purge_portfolio_cache(state.cloudflare.clone(), &album.slug);
    Ok((StatusCode::CREATED, Json(album)))
}

async fn list_albums(State(state): State<AppState>) -> ApiResult<Json<Vec<Album>>> {
    let albums = with_db(&state, |conn| {
        conn.prepare("SELECT * FROM albums ORDER BY sort_order, created_at DESC")?
            .query_map([], Album::from_row)?
            .collect()
    })
    .await?;
    Ok(Json(albums))
}

async fn delete_album(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let album_id = id.clone();
    let (slug, keys) = with_db(&state, move |conn| {
        let tx = conn.transaction()?;
        let slug: Option<String> = tx
            .query_row(
                "SELECT slug FROM albums WHERE id = ?1",
                [&album_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(slug) = slug else {
            return Ok(None);
        };
        // Detach pending uploads so none can be committed from here on. The
        // sweep removes their objects once their URLs have expired.
        tx.execute(
            "UPDATE uploads SET album_id = '' WHERE album_id = ?1",
            [&album_id],
        )?;
        let keys = tx
            .prepare(
                "SELECT thumb_key FROM media WHERE album_id = ?1
                 UNION ALL SELECT display_key FROM media WHERE album_id = ?1",
            )?
            .query_map([&album_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        tx.commit()?;
        Ok(Some((slug, keys)))
    })
    .await?
    .ok_or_else(|| ApiError::not_found("album"))?;

    // Objects first: if this fails, the rows remain and it can be retried.
    if !keys.is_empty() {
        storage_client(&state)?.delete_objects(&keys).await?;
    }
    with_db(&state, move |conn| {
        conn.execute("DELETE FROM albums WHERE id = ?1", [&id])
    })
    .await?;
    purge_portfolio_cache(state.cloudflare.clone(), &slug);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------- media

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Image,
    Video,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresignRequest {
    album_id: String,
    kind: Kind,
    thumb_bytes: u64,
    display_bytes: u64,
    aspect_ratio: String,
    alt: String,
    /// Defaults to webp.
    thumb_ext: Option<String>,
    /// Defaults to webp for images and mp4 for video.
    display_ext: Option<String>,
}

#[derive(Serialize)]
struct Upload {
    key: String,
    url: String,
    /// Headers the browser must send unchanged. It sets Content-Length itself.
    headers: HashMap<&'static str, &'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PresignResponse {
    media_id: String,
    thumb: Upload,
    display: Upload,
    expires_in: u64,
}

/// `3/4`, `16/9` and the like.
fn is_valid_aspect_ratio(value: &str) -> bool {
    value.split_once('/').is_some_and(|(width, height)| {
        [width, height]
            .iter()
            .all(|side| side.parse::<u32>().is_ok_and(|n| n > 0))
    })
}

/// True when storing `incoming` more bytes would pass the soft limit.
fn exceeds_quota(used: u64, incoming: u64, limit: u64) -> bool {
    used.checked_add(incoming)
        .is_none_or(|projected| projected > limit)
}

/// Picks and signs one object of an upload.
fn signed_upload(
    b2: &B2,
    area: &str,
    slug: &str,
    extension: &str,
    wants_video: bool,
    bytes: u64,
) -> ApiResult<Upload> {
    let content_type = b2::content_type_for(extension)
        .filter(|content_type| content_type.starts_with("video/") == wants_video)
        .ok_or_else(|| {
            ApiError::bad_request(format!("extension not allowed for {area}: {extension}"))
        })?;
    let key = b2::new_key(area, slug, extension)
        .ok_or_else(|| ApiError::internal("generated an invalid key"))?;
    let url = b2.presign_put(&key, content_type, bytes, b2::UPLOAD_URL_SECS)?;
    Ok(Upload {
        key,
        url,
        headers: HashMap::from([
            ("content-type", content_type),
            ("cache-control", b2::CACHE_CONTROL),
        ]),
    })
}

/// Removes abandoned uploads from B2, then forgets them. A failure leaves the
/// rows in place, still counted against the quota, to be retried later.
async fn sweep_expired_uploads(state: &AppState, b2: &B2) -> ApiResult<()> {
    let now = Utc::now().timestamp();
    let expired: Vec<(String, String, String)> = with_db(state, move |conn| {
        conn.prepare(
            "SELECT id, thumb_key, display_key FROM uploads
             WHERE expires_at <= ?1 LIMIT ?2",
        )?
        .query_map(params![now, SWEEP_BATCH], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect()
    })
    .await?;
    if expired.is_empty() {
        return Ok(());
    }

    let keys: Vec<String> = expired
        .iter()
        .flat_map(|(_, thumb, display)| [thumb.clone(), display.clone()])
        .collect();
    b2.delete_objects(&keys).await?;

    with_db(state, move |conn| {
        let tx = conn.transaction()?;
        for (id, _, _) in &expired {
            tx.execute("DELETE FROM uploads WHERE id = ?1", [id])?;
        }
        tx.commit()
    })
    .await
}

enum Reserved {
    Yes,
    OverQuota,
    NoAlbum,
}

async fn presign(
    State(state): State<AppState>,
    Json(request): Json<PresignRequest>,
) -> ApiResult<Json<PresignResponse>> {
    let b2 = storage_client(&state)?;
    let video = request.kind == Kind::Video;
    if request.thumb_bytes == 0 || request.display_bytes == 0 {
        return Err(ApiError::bad_request("sizes must be greater than zero"));
    }
    if !is_valid_aspect_ratio(&request.aspect_ratio) {
        return Err(ApiError::bad_request("aspectRatio must look like 3/4"));
    }
    if request.alt.trim().is_empty() || request.alt.len() > 500 {
        return Err(ApiError::bad_request("alt is required, up to 500 bytes"));
    }

    if let Err(error) = sweep_expired_uploads(&state, b2).await {
        tracing::warn!("could not clean up expired uploads: {}", error.1);
    }

    let album_id = request.album_id.clone();
    let slug: String = with_db(&state, move |conn| {
        conn.query_row("SELECT slug FROM albums WHERE id = ?1", [album_id], |row| {
            row.get(0)
        })
        .optional()
    })
    .await?
    .ok_or_else(|| ApiError::not_found("album"))?;

    let thumb = signed_upload(
        b2,
        "thumbs",
        &slug,
        request.thumb_ext.as_deref().unwrap_or("webp"),
        false,
        request.thumb_bytes,
    )?;
    let default_ext = if video { "mp4" } else { "webp" };
    let display = signed_upload(
        b2,
        "display",
        &slug,
        request.display_ext.as_deref().unwrap_or(default_ext),
        video,
        request.display_bytes,
    )?;

    let media_id = Uuid::new_v4().to_string();
    let (id, thumb_key, display_key) = (media_id.clone(), thumb.key.clone(), display.key.clone());
    let limit = state.soft_limit_bytes;

    // The check and the reservation share one transaction, so parallel
    // requests cannot both fit into the same free space.
    let reserved = with_db(&state, move |conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let used: i64 = tx.query_row(
            "SELECT (SELECT COALESCE(SUM(bytes_stored), 0) FROM media)
                  + (SELECT COALESCE(SUM(thumb_bytes + display_bytes), 0) FROM uploads)",
            [],
            |row| row.get(0),
        )?;
        let incoming = request.thumb_bytes.saturating_add(request.display_bytes);
        if exceeds_quota(used.max(0) as u64, incoming, limit) {
            return Ok(Reserved::OverQuota);
        }
        let now = Utc::now().timestamp();
        let inserted = tx.execute(
            "INSERT INTO uploads (id, album_id, kind, thumb_key, display_key,
                                  thumb_bytes, display_bytes, aspect_ratio, alt,
                                  created_at, expires_at)
             SELECT ?1, id, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
             FROM albums WHERE id = ?2",
            params![
                id,
                request.album_id,
                request.kind.as_str(),
                thumb_key,
                display_key,
                // Within the limit, so both fit in an i64.
                request.thumb_bytes as i64,
                request.display_bytes as i64,
                request.aspect_ratio,
                request.alt,
                now,
                now + RESERVATION_SECS
            ],
        )?;
        tx.commit()?;
        Ok(if inserted == 1 {
            Reserved::Yes
        } else {
            Reserved::NoAlbum
        })
    })
    .await?;

    match reserved {
        Reserved::Yes => Ok(Json(PresignResponse {
            media_id,
            thumb,
            display,
            expires_in: b2::UPLOAD_URL_SECS,
        })),
        Reserved::OverQuota => Err(ApiError::new(
            StatusCode::INSUFFICIENT_STORAGE,
            "storage soft limit reached",
        )),
        Reserved::NoAlbum => Err(ApiError::not_found("album")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitRequest {
    album_id: String,
    thumb_key: String,
    display_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Committed {
    id: String,
    bytes_stored: i64,
}

async fn commit(
    State(state): State<AppState>,
    Json(request): Json<CommitRequest>,
) -> ApiResult<(StatusCode, Json<Committed>)> {
    let b2 = storage_client(&state)?;
    if !b2::is_valid_key(&request.thumb_key) || !b2::is_valid_key(&request.display_key) {
        return Err(ApiError::bad_request("invalid object key"));
    }
    let unknown = || ApiError::bad_request("no pending upload for this album and these keys");

    let now = Utc::now().timestamp();
    let (id, thumb_bytes, display_bytes): (String, i64, i64) = with_db(&state, {
        let album = request.album_id.clone();
        let thumb = request.thumb_key.clone();
        let display = request.display_key.clone();
        move |conn| {
            conn.query_row(
                "SELECT id, thumb_bytes, display_bytes FROM uploads
                 WHERE album_id = ?1 AND thumb_key = ?2 AND display_key = ?3
                   AND expires_at > ?4",
                params![album, thumb, display, now],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
        }
    })
    .await?
    .ok_or_else(unknown)?;

    for (key, expected) in [
        (&request.thumb_key, thumb_bytes),
        (&request.display_key, display_bytes),
    ] {
        if b2.object_size(key).await? != Some(expected as u64) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                format!("upload missing or incomplete: {key}"),
            ));
        }
    }

    let media_id = id.clone();
    let inserted = with_db(&state, move |conn| {
        let tx = conn.transaction()?;
        // Rechecked here: the album or the reservation may have gone, or the
        // upload been committed, while B2 was being asked.
        let inserted = tx.execute(
            "INSERT INTO media (id, album_id, kind, thumb_key, display_key,
                                bytes_stored, aspect_ratio, alt, created_at)
             SELECT u.id, u.album_id, u.kind, u.thumb_key, u.display_key,
                    u.thumb_bytes + u.display_bytes, u.aspect_ratio, u.alt, ?2
             FROM uploads u JOIN albums a ON a.id = u.album_id
             WHERE u.id = ?1 AND u.expires_at > ?2",
            params![media_id, Utc::now().timestamp()],
        )?;
        if inserted == 1 {
            tx.execute("DELETE FROM uploads WHERE id = ?1", [&media_id])?;
        }
        let slug: Option<String> = tx
            .query_row(
                "SELECT a.slug FROM media m JOIN albums a ON a.id = m.album_id
                 WHERE m.id = ?1",
                [&media_id],
                |row| row.get(0),
            )
            .optional()?;
        tx.commit()?;
        Ok(slug.filter(|_| inserted == 1))
    })
    .await?;

    let slug = inserted.ok_or_else(unknown)?;
    purge_portfolio_cache(state.cloudflare.clone(), &slug);
    Ok((
        StatusCode::CREATED,
        Json(Committed {
            id,
            bytes_stored: thumb_bytes + display_bytes,
        }),
    ))
}

async fn delete_media(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let media_id = id.clone();
    let (keys, slug): ([String; 2], String) = with_db(&state, move |conn| {
        conn.query_row(
            "SELECT m.thumb_key, m.display_key, a.slug
             FROM media m JOIN albums a ON a.id = m.album_id WHERE m.id = ?1",
            [media_id],
            |row| Ok(([row.get(0)?, row.get(1)?], row.get(2)?)),
        )
        .optional()
    })
    .await?
    .ok_or_else(|| ApiError::not_found("media"))?;

    storage_client(&state)?.delete_objects(&keys).await?;
    with_db(&state, move |conn| {
        conn.execute("DELETE FROM media WHERE id = ?1", [id])
    })
    .await?;
    purge_portfolio_cache(state.cloudflare.clone(), &slug);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    id: String,
    album_slug: String,
    kind: String,
    thumb_url: String,
    display_url: String,
    bytes_stored: i64,
    alt: String,
    created_at: i64,
}

async fn list_media(State(state): State<AppState>) -> ApiResult<Json<Vec<Media>>> {
    let b2 = storage_client(&state)?;
    let mut media: Vec<Media> = with_db(&state, |conn| {
        conn.prepare(
            "SELECT m.id, a.slug, m.kind, m.thumb_key, m.display_key,
                    m.bytes_stored, m.alt, m.created_at
             FROM media m JOIN albums a ON a.id = m.album_id
             ORDER BY m.created_at DESC",
        )?
        .query_map([], |row| {
            Ok(Media {
                id: row.get(0)?,
                album_slug: row.get(1)?,
                kind: row.get(2)?,
                // Keys here, signed below.
                thumb_url: row.get(3)?,
                display_url: row.get(4)?,
                bytes_stored: row.get(5)?,
                alt: row.get(6)?,
                created_at: row.get(7)?,
            })
        })?
        .collect()
    })
    .await?;
    for item in &mut media {
        item.thumb_url = b2.presign_get(&item.thumb_url, PREVIEW_URL_SECS);
        item.display_url = b2.presign_get(&item.display_url, PREVIEW_URL_SECS);
    }
    Ok(Json(media))
}

// ---------------------------------------------------------------- storage

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Storage {
    used_bytes: u64,
    soft_limit_bytes: u64,
    free_tier_bytes: u64,
    warning_threshold_reached: bool,
}

async fn storage(State(state): State<AppState>) -> ApiResult<Json<Storage>> {
    let used: i64 = with_db(&state, |conn| {
        conn.query_row(
            "SELECT COALESCE(SUM(bytes_stored), 0) FROM media",
            [],
            |row| row.get(0),
        )
    })
    .await?;
    let used_bytes = used.max(0) as u64;
    Ok(Json(Storage {
        used_bytes,
        soft_limit_bytes: state.soft_limit_bytes,
        free_tier_bytes: FREE_TIER_BYTES,
        warning_threshold_reached: used_bytes >= WARNING_BYTES,
    }))
}

#[cfg(test)]
#[path = "admin_media_tests.rs"]
mod tests;
