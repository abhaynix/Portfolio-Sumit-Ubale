//! The public portfolio and client galleries, through the whole app.

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{HeaderMap, StatusCode, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{AppState, admin_router, app, auth::Auth};

fn state() -> AppState {
    let state = AppState::for_test(None, Auth::with_share_secret(&[3; 32]));
    state
        .db
        .lock()
        .unwrap()
        .execute_batch(
            "INSERT INTO albums (id, slug, title, category, visibility, drive_download_url,
                                 expires_at, created_at) VALUES
                 ('pub', 'haldi', 'Haldi', 'haldi', 'public', NULL, NULL, 2),
                 ('pub2', 'vows', 'Vows', 'weddings', 'public', NULL, NULL, 1),
                 ('un', 'riya', 'Riya', 'clients', 'unlisted', 'https://drive.google.com/riya',
                  9999999999, 0),
                 ('old', 'past', 'Past', 'clients', 'unlisted', 'https://drive.google.com/past',
                  1, 0),
                 ('pin', 'secret', 'Secret', 'clients', 'pin', 'https://drive.google.com/secret',
                  9999999999, 0),
                 ('priv', 'hidden', 'Hidden', 'private-cat', 'private', NULL, NULL, 0);
             INSERT INTO media (id, album_id, kind, thumb_key, display_key, aspect_ratio, alt,
                                sort_order, created_at) VALUES
                 ('m1', 'pub', 'image', 'thumbs/haldi/1', 'display/haldi/1', '3/4', 'a', 0, 2),
                 ('m2', 'pub', 'image', 'thumbs/haldi/2', 'display/haldi/2', '3/4', 'b', 0, 1),
                 ('m3', 'pub2', 'image', 'thumbs/vows/3', 'display/vows/3', '3/4', 'c', 0, 1),
                 ('u1', 'un', 'image', 'thumbs/riya/1', 'display/riya/1', '3/4', 'd', 0, 1),
                 ('o1', 'old', 'image', 'thumbs/past/1', 'display/past/1', '3/4', 'e', 0, 1),
                 ('p1', 'pin', 'image', 'thumbs/secret/1', 'display/secret/1', '3/4', 'f', 0, 1),
                 ('h1', 'priv', 'image', 'thumbs/hidden/1', 'display/hidden/1', '3/4', 'g', 0, 1);",
        )
        .unwrap();
    let hash = tokio::task::block_in_place(|| {
        tokio::runtime::Handle::current().block_on(state.auth.hash_secret("246810".to_owned()))
    });
    state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE albums SET pin_hash = ?1 WHERE id = 'pin'", [hash])
        .unwrap();
    state
}

async fn call(state: &AppState, request: Request) -> (StatusCode, HeaderMap, Value) {
    let dir = std::env::temp_dir().join("no-site-here");
    let response = app(state.clone(), &dir).oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn get(state: &AppState, uri: &str, cookie: Option<&str>) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::get(uri);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    call(state, request.body(Body::empty()).unwrap()).await
}

async fn unlock(state: &AppState, slug: &str, pin: &str) -> (StatusCode, HeaderMap, Value) {
    let request = Request::post(format!("/api/share/{slug}/unlock"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "pin": pin }).to_string()))
        .unwrap();
    call(state, request).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_portfolio_has_public_albums_only() {
    let state = state();
    let (status, headers, body) = get(&state, "/api/portfolio", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "public, max-age=60, s-maxage=300, stale-while-revalidate=86400"
    );
    let text = body.to_string();
    for absent in [
        "riya",
        "past",
        "secret",
        "hidden",
        "private-cat",
        "drive.google",
        "sirv",
    ] {
        assert!(!text.contains(absent), "{absent}");
    }
    let haldi = &body["portfolio"]["images"]["haldi"];
    assert_eq!(haldi.as_array().unwrap().len(), 2);
    assert_eq!(haldi[0]["thumbSrc"], "https://media.supf.in/thumbs/haldi/1");
    assert_eq!(
        haldi[0]["displaySrc"],
        "https://media.supf.in/display/haldi/1"
    );
    assert_eq!(haldi[0]["src"], haldi[0]["displaySrc"]);
    assert_eq!(body["portfolio"]["categories"][0]["slug"], "all");
    assert_eq!(body["nextCursor"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_portfolio_pages_by_cursor_and_filters_by_category() {
    let state = state();
    let (_, _, first) = get(&state, "/api/portfolio?limit=2", None).await;
    assert_eq!(first["nextCursor"], "m2");
    let (_, _, rest) = get(&state, "/api/portfolio?limit=2&cursor=m2", None).await;
    assert_eq!(rest["portfolio"]["images"]["weddings"][0]["id"], "m3");
    assert!(rest["portfolio"]["images"].get("haldi").is_none());
    assert_eq!(rest["nextCursor"], Value::Null);

    let (_, _, only) = get(&state, "/api/portfolio?category=weddings", None).await;
    assert_eq!(only["portfolio"]["images"].as_object().unwrap().len(), 1);
    let (_, _, none) = get(&state, "/api/portfolio?category=private-cat", None).await;
    assert!(none["portfolio"]["images"].as_object().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn shared_albums_hide_expired_downloads() {
    let state = state();
    for slug in ["haldi", "hidden", "nothing"] {
        let (status, headers, _) = get(&state, &format!("/api/share/{slug}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{slug}");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(headers["x-robots-tag"], "noindex, nofollow");
    }
    let (_, headers, open) = get(&state, "/api/share/riya", None).await;
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers["x-robots-tag"], "noindex, nofollow");
    assert_eq!(open["locked"], false);
    assert_eq!(open["isDownloadExpired"], false);
    assert_eq!(open["driveDownloadUrl"], "https://drive.google.com/riya");
    assert_eq!(open["media"].as_array().unwrap().len(), 1);

    let (_, _, past) = get(&state, "/api/share/past", None).await;
    assert_eq!(past["isDownloadExpired"], true);
    assert_eq!(past["driveDownloadUrl"], Value::Null);
    assert!(!past.to_string().contains("drive.google"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_album_is_locked_until_unlocked() {
    let state = state();
    let (status, _, locked) = get(&state, "/api/share/secret", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        locked,
        json!({ "locked": true, "title": "Secret", "expiresAt": 9999999999_i64 })
    );
    let forged = get(
        &state,
        "/api/share/secret",
        Some("sup_album_secret=9999999999.AAAA"),
    )
    .await;
    assert_eq!(forged.2["locked"], true);

    let (status, headers, _) = unlock(&state, "secret", "246810").await;
    assert_eq!(status, StatusCode::OK);
    let set = headers[header::SET_COOKIE].to_str().unwrap();
    for flag in ["HttpOnly", "Secure", "SameSite=Lax", "Max-Age=86400"] {
        assert!(set.contains(flag), "{flag}");
    }
    let cookie = set.split(';').next().unwrap();
    assert!(cookie.starts_with("sup_album_secret="));
    let (_, _, open) = get(&state, "/api/share/secret", Some(cookie)).await;
    assert_eq!(open["locked"], false);
    assert_eq!(open["media"][0]["id"], "p1");

    // A new PIN ends old sessions.
    state
        .db
        .lock()
        .unwrap()
        .execute(
            "UPDATE albums SET pin_hash = 'changed' WHERE id = 'pin'",
            [],
        )
        .unwrap();
    let (_, _, after) = get(&state, "/api/share/secret", Some(cookie)).await;
    assert_eq!(after["locked"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sixth_wrong_pin_is_limited() {
    let state = state();
    for _ in 0..5 {
        let (status, _, _) = unlock(&state, "secret", "000000").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, headers, _) = unlock(&state, "secret", "246810").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(headers.contains_key(header::RETRY_AFTER));
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
}

#[tokio::test(flavor = "multi_thread")]
async fn drive_routes_are_behind_the_admin_check() {
    let state = state();
    let _ = admin_router(&state);
    for (method, uri) in [
        ("POST", "/api/admin/drive/sync"),
        ("GET", "/api/admin/drive/status"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .body(Body::empty())
            .unwrap();
        // Refused because no admin mode is configured.
        let (status, _, body) = call(&state, request).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"], "admin access is not configured");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn redirects_and_security_headers_are_applied() {
    let state = state();
    let (status, headers, _) = get(&state, "/shrigonda?x=1", None).await;
    assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(
        headers[header::LOCATION],
        "/wedding-photographer-shrigonda?x=1"
    );
    let csp = headers["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("img-src 'self' data: blob: https://media.supf.in"));
    assert!(csp.contains("connect-src 'self' https://formsubmit.co https://*.backblazeb2.com;"));
    assert!(!csp.contains("sirv"));
    for (name, value) in [
        ("x-frame-options", "SAMEORIGIN"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
    ] {
        assert_eq!(headers[name], value);
    }
}
