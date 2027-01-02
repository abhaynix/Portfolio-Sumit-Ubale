use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::{Method, header},
};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::{auth::Auth, cloudflare::Cloudflare};

/// Stands in for B2: answers HEAD with a stored size and records deletes.
#[derive(Clone, Default)]
struct FakeB2 {
    sizes: Arc<Mutex<HashMap<String, u64>>>,
    deleted: Arc<Mutex<String>>,
    refuse_deletes: Arc<AtomicBool>,
}

impl FakeB2 {
    async fn start(&self) -> String {
        let fake = self.clone();
        let app = Router::new().fallback(move |request: Request| {
            let fake = fake.clone();
            async move {
                let path = request.uri().path().to_owned();
                if request.method() == Method::HEAD {
                    let key = path.trim_start_matches("/bucket/");
                    return match fake.sizes.lock().unwrap().get(key) {
                        Some(size) => {
                            ([(header::CONTENT_LENGTH, size.to_string())], ()).into_response()
                        }
                        None => StatusCode::NOT_FOUND.into_response(),
                    };
                }
                assert_eq!(request.method(), Method::DELETE);
                if fake.refuse_deletes.load(Ordering::Relaxed) {
                    return StatusCode::FORBIDDEN.into_response();
                }
                let mut deleted = fake.deleted.lock().unwrap();
                deleted.push_str(&path);
                deleted.push('\n');
                StatusCode::NO_CONTENT.into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }
}

struct Api {
    state: AppState,
    fake: FakeB2,
}

impl Api {
    async fn new(soft_limit_bytes: u64) -> Self {
        let fake = FakeB2::default();
        let endpoint = fake.start().await;
        let mut state = AppState::for_test(Some(b2::test_client(&endpoint)), Auth::disabled());
        state.soft_limit_bytes = soft_limit_bytes;
        Self { state, fake }
    }

    async fn call(&self, method: &str, uri: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router()
            .with_state(self.state.clone())
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn album(&self) -> String {
        let (status, body) = self
            .call(
                "POST",
                "/albums",
                json!({ "slug": "haldi", "title": "Haldi", "category": "haldi" }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_str().unwrap().to_owned()
    }

    async fn presign(&self, album: &str, thumb: u64, display: u64) -> (StatusCode, Value) {
        self.call(
            "POST",
            "/media/presign",
            json!({ "albumId": album, "kind": "image", "thumbBytes": thumb,
                    "displayBytes": display, "aspectRatio": "3/4", "alt": "Haldi" }),
        )
        .await
    }

    /// Pretends the browser uploaded both objects.
    fn upload(&self, presigned: &Value, thumb: u64, display: u64) {
        let mut sizes = self.fake.sizes.lock().unwrap();
        for (part, size) in [("thumb", thumb), ("display", display)] {
            sizes.insert(presigned[part]["key"].as_str().unwrap().to_owned(), size);
        }
    }

    async fn commit(&self, album: &str, presigned: &Value) -> (StatusCode, Value) {
        self.call(
            "POST",
            "/media/commit",
            json!({ "albumId": album, "thumbKey": presigned["thumb"]["key"],
                    "displayKey": presigned["display"]["key"] }),
        )
        .await
    }

    async fn used_bytes(&self) -> u64 {
        let (_, body) = self.call("GET", "/storage", Value::Null).await;
        body["usedBytes"].as_u64().unwrap()
    }
}

#[test]
fn quota_guard_stops_at_the_soft_limit() {
    let limit = DEFAULT_SOFT_LIMIT_BYTES;
    assert!(!exceeds_quota(limit - 10, 10, limit));
    assert!(exceeds_quota(limit - 10, 11, limit));
    assert!(exceeds_quota(limit, 1, limit));
    assert!(exceeds_quota(u64::MAX, 1, limit));
}

#[tokio::test]
async fn presign_returns_507_past_9_5_gb() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;
    api.state
        .db
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO media (id, album_id, kind, thumb_key, display_key,
                                bytes_stored, aspect_ratio, alt, created_at)
             VALUES ('old', ?1, 'image', 't', 'd', ?2, '1/1', 'old', 0)",
            params![album, (DEFAULT_SOFT_LIMIT_BYTES - 1000) as i64],
        )
        .unwrap();

    assert_eq!(
        api.presign(&album, 500, 501).await.0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert_eq!(api.presign(&album, 500, 500).await.0, StatusCode::OK);
    // The reservation above has used the remaining space.
    assert_eq!(
        api.presign(&album, 1, 1).await.0,
        StatusCode::INSUFFICIENT_STORAGE
    );
    assert_eq!(
        api.presign(&album, u64::MAX, u64::MAX).await.0,
        StatusCode::INSUFFICIENT_STORAGE
    );
}

#[tokio::test]
async fn presign_rejects_disallowed_extensions() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;

    for (kind, ext) in [
        ("image", "png"),
        ("image", "svg"),
        ("image", "mp4"),
        ("video", "webp"),
        ("image", "../x"),
    ] {
        let (status, _) = api
            .call(
                "POST",
                "/media/presign",
                json!({ "albumId": album, "kind": kind, "thumbBytes": 1, "displayBytes": 1,
                        "aspectRatio": "1/1", "alt": "x", "displayExt": ext }),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind} {ext}");
    }
}

#[tokio::test]
async fn upload_commit_and_delete() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;
    let (status, presigned) = api.presign(&album, 10, 20).await;
    assert_eq!(status, StatusCode::OK, "{presigned}");
    let thumb = presigned["thumb"]["key"].as_str().unwrap();
    assert!(thumb.starts_with("thumbs/haldi/") && thumb.ends_with(".webp"));

    // Nothing uploaded yet, then the wrong size.
    assert_eq!(api.commit(&album, &presigned).await.0, StatusCode::CONFLICT);
    api.upload(&presigned, 10, 21);
    assert_eq!(api.commit(&album, &presigned).await.0, StatusCode::CONFLICT);

    api.upload(&presigned, 10, 20);
    assert_eq!(
        api.commit("another-album", &presigned).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, committed) = api.commit(&album, &presigned).await;
    assert_eq!(status, StatusCode::CREATED, "{committed}");
    assert_eq!(committed["bytesStored"], 30);
    assert_eq!(
        api.commit(&album, &presigned).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(api.used_bytes().await, 30);

    let (status, listed) = api.call("GET", "/media", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed[0]["albumSlug"], "haldi");
    let url = listed[0]["thumbUrl"].as_str().unwrap();
    assert_eq!(url, format!("https://media.supf.in/{thumb}"));

    let uri = format!("/media/{}", committed["id"].as_str().unwrap());
    assert_eq!(
        api.call("DELETE", &uri, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(api.used_bytes().await, 0);
    let deleted = api.fake.deleted.lock().unwrap().clone();
    assert!(deleted.contains(thumb));
    assert!(deleted.contains(presigned["display"]["key"].as_str().unwrap()));
}

#[tokio::test]
async fn deleting_an_album_removes_its_objects_and_blocks_pending_uploads() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;
    let (_, stored) = api.presign(&album, 1, 2).await;
    api.upload(&stored, 1, 2);
    api.commit(&album, &stored).await;
    let (_, pending) = api.presign(&album, 3, 4).await;
    api.upload(&pending, 3, 4);

    let uri = format!("/albums/{album}");
    assert_eq!(
        api.call("DELETE", &uri, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        api.commit(&album, &pending).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(api.used_bytes().await, 0);
    assert!(
        api.fake
            .deleted
            .lock()
            .unwrap()
            .contains(stored["thumb"]["key"].as_str().unwrap())
    );
    assert_eq!(
        api.call("DELETE", &uri, Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn expired_uploads_are_removed_and_free_their_space() {
    let api = Api::new(100).await;
    let album = api.album().await;
    let (_, abandoned) = api.presign(&album, 50, 50).await;
    api.state
        .db
        .lock()
        .unwrap()
        .execute("UPDATE uploads SET expires_at = 0", [])
        .unwrap();

    assert_eq!(api.presign(&album, 50, 50).await.0, StatusCode::OK);
    assert!(
        api.fake
            .deleted
            .lock()
            .unwrap()
            .contains(abandoned["thumb"]["key"].as_str().unwrap())
    );
}

#[tokio::test]
async fn albums_are_validated_listed_and_unique() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    api.album().await;
    let album = |slug: &str| json!({ "slug": slug, "title": "T", "category": "c" });

    assert_eq!(
        api.call("POST", "/albums", album("haldi")).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        api.call("POST", "/albums", album("../etc")).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, albums) = api.call("GET", "/albums", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(albums.as_array().unwrap().len(), 1);
    assert_eq!(albums[0]["visibility"], "public");
}

#[tokio::test]
async fn media_stays_listed_when_b2_refuses_the_delete() {
    let api = Api::new(1_000).await;
    let album = api.album().await;
    let (_, presigned) = api.presign(&album, 4, 10).await;
    api.upload(&presigned, 4, 10);
    let (status, committed) = api
        .call(
            "POST",
            "/media/commit",
            json!({ "albumId": album, "thumbKey": presigned["thumb"]["key"],
                    "displayKey": presigned["display"]["key"] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{committed}");

    api.fake.refuse_deletes.store(true, Ordering::Relaxed);
    let uri = format!("/media/{}", committed["id"].as_str().unwrap());
    let (status, _) = api.call("DELETE", &uri, Value::Null).await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let (_, storage) = api.call("GET", "/storage", Value::Null).await;
    assert_eq!(storage["usedBytes"], 14);
}

#[tokio::test]
async fn changes_purge_the_portfolio_url() {
    let (sent, mut purges) = tokio::sync::mpsc::unbounded_channel();
    let cloudflare = Router::new().fallback(move |request: Request| {
        let sent = sent.clone();
        async move {
            assert_eq!(request.uri().path(), "/zones/zone/purge_cache");
            assert_eq!(request.headers()[header::AUTHORIZATION], "Bearer token");
            let body = to_bytes(request.into_body(), 4096).await.unwrap();
            sent.send(serde_json::from_slice::<Value>(&body).unwrap())
                .unwrap();
            Json(json!({ "success": true }))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, cloudflare).await.unwrap() });

    let mut api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    api.state.cloudflare = Some(Arc::new(Cloudflare::new(
        &url,
        "zone".to_owned(),
        "token".to_owned(),
    )));
    let expected = json!({ "files": ["https://supf.in/api/portfolio"] });
    let mut next = async || {
        let purge = tokio::time::timeout(std::time::Duration::from_secs(5), purges.recv());
        assert_eq!(purge.await.unwrap().unwrap(), expected);
    };

    let album = api.album().await;
    next().await;
    let (_, presigned) = api.presign(&album, 1, 2).await;
    api.upload(&presigned, 1, 2);
    let (_, committed) = api.commit(&album, &presigned).await;
    next().await;
    let uri = format!("/media/{}", committed["id"].as_str().unwrap());
    api.call("DELETE", &uri, Value::Null).await;
    next().await;
    api.call("DELETE", &format!("/albums/{album}"), Value::Null)
        .await;
    next().await;
}

#[tokio::test]
async fn embeds_accept_only_youtube_and_vimeo() {
    for (link, player) in [
        (
            "https://youtu.be/abc_-1",
            "https://www.youtube-nocookie.com/embed/abc_-1",
        ),
        (
            "https://www.youtube.com/watch?v=xyz",
            "https://www.youtube-nocookie.com/embed/xyz",
        ),
        (
            "https://vimeo.com/123/abc",
            "https://player.vimeo.com/video/123?h=abc",
        ),
        (
            "https://player.vimeo.com/video/123",
            "https://player.vimeo.com/video/123",
        ),
    ] {
        assert_eq!(embed_url(link).as_deref(), Some(player), "{link}");
    }
    for bad in [
        "http://youtu.be/abc",
        "https://youtube.com.evil.com/watch?v=a",
        "https://youtu.be/a%22b",
        "https://vimeo.com/abc",
        "javascript:alert(1)",
    ] {
        assert_eq!(embed_url(bad), None, "{bad}");
    }

    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;
    let body = json!({ "albumId": album, "url": "https://youtu.be/abc", "alt": "Film" });
    assert_eq!(
        api.call("POST", "/media/embed", body).await.0,
        StatusCode::CREATED
    );
    // Nothing stored, so deleting needs no B2 request.
    let uri = format!("/albums/{album}");
    assert_eq!(
        api.call("DELETE", &uri, Value::Null).await.0,
        StatusCode::NO_CONTENT
    );
    assert!(api.fake.deleted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn albums_can_be_updated_and_pin_albums_need_a_pin() {
    let api = Api::new(DEFAULT_SOFT_LIMIT_BYTES).await;
    let album = api.album().await;
    let uri = format!("/albums/{album}");
    let patch = |body| api.call("PATCH", &uri, body);

    assert_eq!(
        patch(json!({ "visibility": "pin" })).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        patch(json!({ "pin": "12" })).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, updated) = patch(json!({ "visibility": "pin", "pin": "246810",
        "expiresInDays": 30, "driveDownloadUrl": "https://drive.google.com/a" }))
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["visibility"], "pin");
    assert!(updated["expiresAt"].as_i64().unwrap() > Utc::now().timestamp());
    assert!(!updated.to_string().contains("argon2"));

    let (_, cleared) = patch(json!({ "driveDownloadUrl": "", "expiresInDays": 0 })).await;
    assert_eq!(cleared["driveDownloadUrl"], Value::Null);
    assert_eq!(cleared["expiresAt"], Value::Null);
}
