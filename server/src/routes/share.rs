//! Client galleries at `/share/:slug`: unlisted, or behind a PIN.
//!
//! `Cache-Control: no-store` and `X-Robots-Tag` are added for `/api/share/*`
//! by the headers middleware, so errors carry them too.

use std::time::Instant;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequest, Path, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::Utc;
use rusqlite::OptionalExtension;
use serde::Deserialize;

use crate::{
    AppState,
    media::{ITEM_COLUMNS, Item},
    routes::admin_media::{ApiError, ApiResult, with_db},
};

const COOKIE_SECS: i64 = 24 * 60 * 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/share/{slug}", get(show))
        .route("/api/share/{slug}/unlock", post(unlock))
        .layer(DefaultBodyLimit::max(4096))
}

struct Album {
    id: String,
    title: String,
    visibility: String,
    pin_hash: Option<String>,
    drive_download_url: Option<String>,
    expires_at: Option<i64>,
}

/// Public and private albums are not shared: they are simply not found.
async fn find(state: &AppState, slug: String) -> ApiResult<Album> {
    with_db(state, move |conn| {
        conn.query_row(
            "SELECT id, title, visibility, pin_hash, drive_download_url, expires_at
             FROM albums WHERE slug = ?1 AND visibility IN ('unlisted', 'pin')",
            [slug],
            |row| {
                Ok(Album {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    visibility: row.get(2)?,
                    pin_hash: row.get(3)?,
                    drive_download_url: row.get(4)?,
                    expires_at: row.get(5)?,
                })
            },
        )
        .optional()
    })
    .await?
    .ok_or_else(|| ApiError::not_found("album"))
}

fn cookie_name(slug: &str) -> String {
    format!("sup_album_{slug}")
}

async fn show(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let album = find(&state, slug.clone()).await?;

    if album.visibility == "pin" {
        let name = cookie_name(&slug);
        let unlocked = album.pin_hash.as_deref().is_some_and(|hash| {
            headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .flat_map(|value| value.split(';'))
                .filter_map(|pair| pair.trim().split_once('='))
                .any(|(key, value)| key == name && state.auth.valid_share(value, &album.id, hash))
        });
        if !unlocked {
            // Nothing else: no media, no download link.
            return Ok(Json(serde_json::json!({
                "locked": true,
                "title": album.title,
                "expiresAt": album.expires_at,
            }))
            .into_response());
        }
    }

    let cdn = state.media_cdn.clone();
    let album_id = album.id.clone();
    let media = with_db(&state, move |conn| {
        conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM media m JOIN albums a ON a.id = m.album_id
             WHERE a.id = ?1 ORDER BY m.sort_order, m.created_at DESC, m.id"
        ))?
        .query_map([album_id], |row| Item::from_row(row, &cdn))?
        .collect::<rusqlite::Result<Vec<_>>>()
    })
    .await?;

    let expired = album
        .expires_at
        .is_some_and(|at| at <= Utc::now().timestamp());
    Ok(Json(serde_json::json!({
        "locked": false,
        "title": album.title,
        "expiresAt": album.expires_at,
        "isDownloadExpired": expired,
        "driveDownloadUrl": album.drive_download_url.filter(|_| !expired),
        "media": media,
    }))
    .into_response())
}

#[derive(Deserialize)]
struct Unlock {
    pin: String,
}

async fn unlock(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    request: Request,
) -> ApiResult<Response> {
    let album = find(&state, slug.clone()).await?;
    let Some(hash) = album.pin_hash.filter(|_| album.visibility == "pin") else {
        return Err(ApiError::not_found("album"));
    };
    if !state.auth.can_share() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "client galleries are not configured",
        ));
    }

    let ip = state.auth.client_ip(&request);
    let now = Instant::now();
    if let Err(wait) = state.auth.share_limiter.reserve(ip, now) {
        let mut response =
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too many wrong PINs").into_response();
        let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        return Ok(response);
    }

    let Json(body) = Json::<Unlock>::from_request(request, &())
        .await
        .map_err(|_| ApiError::bad_request("invalid request"))?;
    if !state.auth.verify_secret(hash.clone(), body.pin).await {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "incorrect PIN"));
    }
    state.auth.share_limiter.release(ip, now);

    let value = state
        .auth
        .share_token(&album.id, &hash, Utc::now().timestamp() + COOKIE_SECS)
        .ok_or_else(|| ApiError::internal("no session secret"))?;
    let cookie = format!(
        "{}={value}; HttpOnly; Secure; SameSite=Lax; Path=/api/share/{slug}; Max-Age={COOKIE_SECS}",
        cookie_name(&slug)
    );
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response())
}
