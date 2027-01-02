//! Admin API for albums, media and storage use.

use std::collections::HashMap;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post},
};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    AppState,
    b2::{self, B2, B2Error},
    cloudflare::purge_portfolio_cache,
    media,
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

const PIN_LENGTH: std::ops::RangeInclusive<usize> = 6..=64;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/albums", post(create_album).get(list_albums))
        .route("/albums/{id}", patch(update_album).delete(delete_album))
        .route("/media/embed", post(add_embed))
        .route("/media", get(list_media))
        .route("/media/presign", post(presign))
        .route("/media/commit", post(commit))
        .route("/media/{id}", delete(delete_media))
        .route("/storage", get(storage))
}

pub struct ApiError(StatusCode, String);

impl ApiError {
    pub fn message(&self) -> &str {
        &self.1
    }

    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self(status, message.into())
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, format!("{what} not found"))
    }

    pub fn internal(error: impl std::fmt::Display) -> Self {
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

pub type ApiResult<T> = Result<T, ApiError>;

/// Runs SQLite work off the async workers.
pub async fn with_db<T: Send + 'static>(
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
    /// Required when visibility is `pin`.
    pin: Option<String>,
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
    check_visibility(&visibility)?;
    if visibility == "pin" && new.pin.is_none() {
        return Err(ApiError::bad_request("a PIN album needs a pin"));
    }
    if new
        .drive_download_url
        .as_deref()
        .is_some_and(|url| !url.starts_with("https://"))
    {
        return Err(ApiError::bad_request("driveDownloadUrl must be https"));
    }
    let pin_hash = match new.pin {
        Some(pin) => Some(hash_pin(&state, pin).await?),
        None => None,
    };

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
                                 drive_download_url, expires_at, sort_order, created_at,
                                 pin_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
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
                album.created_at,
                pin_hash
            ],
        )?;
        Ok((album, inserted))
    })
    .await?;

    if inserted == 0 {
        return Err(ApiError::new(StatusCode::CONFLICT, "slug already exists"));
    }
    purge_portfolio_cache(state.cloudflare.clone());
    Ok((StatusCode::CREATED, Json(album)))
}

fn check_visibility(visibility: &str) -> ApiResult<()> {
    if matches!(visibility, "public" | "unlisted" | "pin" | "private") {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "visibility must be public, unlisted, pin or private",
        ))
    }
}

async fn hash_pin(state: &AppState, pin: String) -> ApiResult<String> {
    if !PIN_LENGTH.contains(&pin.chars().count()) {
        return Err(ApiError::bad_request("the PIN must be 6 to 64 characters"));
    }
    state
        .auth
        .hash_secret(pin)
        .await
        .ok_or_else(|| ApiError::internal("could not hash the PIN"))
}

/// Only the fields present are changed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AlbumChange {
    visibility: Option<String>,
    pin: Option<String>,
    /// Empty removes the link.
    drive_download_url: Option<String>,
    /// Counted from now; 0 removes the expiry.
    expires_in_days: Option<u32>,
}

async fn update_album(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(change): Json<AlbumChange>,
) -> ApiResult<Json<Album>> {
    if let Some(visibility) = &change.visibility {
        check_visibility(visibility)?;
    }
    if change
        .drive_download_url
        .as_deref()
        .is_some_and(|url| !url.is_empty() && !url.starts_with("https://"))
    {
        return Err(ApiError::bad_request("driveDownloadUrl must be https"));
    }
    let pin_hash = match change.pin {
        Some(pin) => Some(hash_pin(&state, pin).await?),
        None => None,
    };
    let expires = change
        .expires_in_days
        .map(|days| (days > 0).then(|| Utc::now().timestamp() + i64::from(days) * 86_400));

    let (album, missing_pin) = with_db(&state, move |conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE albums SET
                 visibility = COALESCE(?2, visibility),
                 pin_hash = COALESCE(?3, pin_hash),
                 drive_download_url = CASE WHEN ?4 IS NULL THEN drive_download_url
                                           ELSE NULLIF(?4, '') END
             WHERE id = ?1",
            params![id, change.visibility, pin_hash, change.drive_download_url],
        )?;
        if let Some(expires_at) = expires {
            tx.execute(
                "UPDATE albums SET expires_at = ?2 WHERE id = ?1",
                params![id, expires_at],
            )?;
        }
        let missing_pin = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM albums
                            WHERE id = ?1 AND visibility = 'pin' AND pin_hash IS NULL)",
            [&id],
            |row| row.get::<_, bool>(0),
        )?;
        let album = tx
            .query_row("SELECT * FROM albums WHERE id = ?1", [&id], Album::from_row)
            .optional()?;
        // Dropped without committing, the change is rolled back.
        if !missing_pin {
            tx.commit()?;
        }
        Ok((album, missing_pin))
    })
    .await?;
    let album = album.ok_or_else(|| ApiError::not_found("album"))?;
    if missing_pin {
        return Err(ApiError::bad_request("a PIN album needs a pin"));
    }
    purge_portfolio_cache(state.cloudflare.clone());
    Ok(Json(album))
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
    let keys = with_db(&state, move |conn| {
        let tx = conn.transaction()?;
        let exists = tx
            .query_row(
                "SELECT 1 FROM albums WHERE id = ?1",
                [&album_id],
                |_| Ok(()),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(None);
        }
        // Detach pending uploads so none can be committed from here on. The
        // sweep removes their objects once their URLs have expired.
        tx.execute(
            "UPDATE uploads SET album_id = '' WHERE album_id = ?1",
            [&album_id],
        )?;
        let keys = tx
            .prepare(
                "SELECT thumb_key FROM media WHERE album_id = ?1 AND thumb_key != ''
                 UNION ALL
                 SELECT display_key FROM media WHERE album_id = ?1 AND display_key != ''",
            )?
            .query_map([&album_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        tx.commit()?;
        Ok(Some(keys))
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
    purge_portfolio_cache(state.cloudflare.clone());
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
pub async fn sweep_expired_uploads(state: &AppState, b2: &B2) -> ApiResult<()> {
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
        tx.commit()?;
        Ok(inserted)
    })
    .await?;

    if inserted == 0 {
        return Err(unknown());
    }
    purge_portfolio_cache(state.cloudflare.clone());
    Ok((
        StatusCode::CREATED,
        Json(Committed {
            id,
            bytes_stored: thumb_bytes + display_bytes,
        }),
    ))
}

/// Removes one item: objects first, so a failure can be retried.
pub async fn remove_media(state: &AppState, id: String) -> ApiResult<()> {
    let media_id = id.clone();
    let keys: [String; 2] = with_db(state, move |conn| {
        conn.query_row(
            "SELECT thumb_key, display_key FROM media WHERE id = ?1",
            [media_id],
            |row| Ok([row.get(0)?, row.get(1)?]),
        )
        .optional()
    })
    .await?
    .ok_or_else(|| ApiError::not_found("media"))?;

    // An embed has nothing stored.
    let keys: Vec<String> = keys.into_iter().filter(|key| !key.is_empty()).collect();
    if !keys.is_empty() {
        storage_client(state)?.delete_objects(&keys).await?;
    }
    with_db(state, move |conn| {
        conn.execute("DELETE FROM media WHERE id = ?1", [id])
    })
    .await?;
    purge_portfolio_cache(state.cloudflare.clone());
    Ok(())
}

async fn delete_media(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    remove_media(&state, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The player URL for a YouTube or Vimeo link, or `None` for anything else.
fn embed_url(link: &str) -> Option<String> {
    let url = reqwest::Url::parse(link).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let path: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    let query = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let id_like = |id: &str| {
        !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    let number = |id: &str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    let youtube =
        |id: String| id_like(&id).then(|| format!("https://www.youtube-nocookie.com/embed/{id}"));
    // An unlisted Vimeo video also needs its hash.
    let vimeo = |id: &str, hash: Option<String>| {
        if !number(id) {
            return None;
        }
        let base = format!("https://player.vimeo.com/video/{id}");
        match hash {
            Some(hash) if id_like(&hash) => Some(format!("{base}?h={hash}")),
            Some(_) => None,
            None => Some(base),
        }
    };
    match (url.host_str()?.trim_start_matches("www."), path.as_slice()) {
        ("youtu.be", [id]) => youtube((*id).to_owned()),
        ("youtube.com" | "m.youtube.com", ["watch"]) => youtube(query("v")?),
        ("youtube.com" | "youtube-nocookie.com", ["embed" | "shorts", id]) => {
            youtube((*id).to_owned())
        }
        ("vimeo.com", [id]) => vimeo(id, query("h")),
        ("vimeo.com", [id, hash]) => vimeo(id, Some((*hash).to_owned())),
        ("player.vimeo.com", ["video", id]) => vimeo(id, query("h")),
        _ => None,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewEmbed {
    album_id: String,
    url: String,
    alt: String,
}

async fn add_embed(
    State(state): State<AppState>,
    Json(new): Json<NewEmbed>,
) -> ApiResult<StatusCode> {
    let embed = embed_url(new.url.trim())
        .ok_or_else(|| ApiError::bad_request("use an https YouTube or Vimeo link"))?;
    if new.alt.trim().is_empty() || new.alt.len() > 500 {
        return Err(ApiError::bad_request("alt is required, up to 500 bytes"));
    }
    let inserted = with_db(&state, move |conn| {
        conn.execute(
            "INSERT INTO media (id, album_id, kind, thumb_key, display_key, aspect_ratio,
                                alt, video_embed_url, created_at)
             SELECT ?1, id, 'video', '', '', '16/9', ?3, ?4, ?5 FROM albums WHERE id = ?2",
            params![
                Uuid::new_v4().to_string(),
                new.album_id,
                new.alt,
                embed,
                Utc::now().timestamp()
            ],
        )
    })
    .await?;
    if inserted == 0 {
        return Err(ApiError::not_found("album"));
    }
    purge_portfolio_cache(state.cloudflare.clone());
    Ok(StatusCode::CREATED)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    id: String,
    album_slug: String,
    kind: String,
    thumb_url: String,
    display_url: String,
    embed_url: Option<String>,
    bytes_stored: i64,
    alt: String,
    created_at: i64,
}

async fn list_media(State(state): State<AppState>) -> ApiResult<Json<Vec<Media>>> {
    let cdn = state.media_cdn.clone();
    let listed = with_db(&state, move |conn| {
        conn.prepare(
            "SELECT m.id, a.slug, m.kind, m.thumb_key, m.display_key, m.video_embed_url,
                    m.bytes_stored, m.alt, m.created_at
             FROM media m JOIN albums a ON a.id = m.album_id
             ORDER BY m.created_at DESC",
        )?
        .query_map([], |row| {
            Ok(Media {
                id: row.get(0)?,
                album_slug: row.get(1)?,
                kind: row.get(2)?,
                thumb_url: media::url(&cdn, &row.get::<_, String>(3)?),
                display_url: media::url(&cdn, &row.get::<_, String>(4)?),
                embed_url: row.get(5)?,
                bytes_stored: row.get(6)?,
                alt: row.get(7)?,
                created_at: row.get(8)?,
            })
        })?
        .collect()
    })
    .await?;
    Ok(Json(listed))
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
