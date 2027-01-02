//! Serves the prerendered site and its API.

mod auth;
mod b2;
mod backup;
mod cloudflare;
mod db;
mod drive_sync;
mod ingest;
mod media;
mod middleware;
mod routes;

use std::{
    env,
    error::Error,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{Next, from_fn, from_fn_with_state},
    response::Response,
    routing::{any, get},
};
use rusqlite::Connection;
use serde::Serialize;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};
use tracing_subscriber::EnvFilter;

use crate::{
    auth::Auth, b2::B2, backup::Backup, cloudflare::Cloudflare, drive_sync::Drive,
    routes::admin_media::DEFAULT_SOFT_LIMIT_BYTES,
};

/// One connection behind a lock: plenty for a single-admin portfolio.
type Db = Arc<Mutex<Connection>>;

#[derive(Clone)]
struct AppState {
    db: Db,
    /// `None` until B2 is configured; routes that need it answer 503.
    b2: Option<Arc<B2>>,
    soft_limit_bytes: u64,
    auth: Arc<Auth>,
    /// `None` until Cloudflare is configured; changes then skip the purge.
    cloudflare: Option<Arc<Cloudflare>>,
    /// Where browsers load media from, without a trailing slash.
    media_cdn: Arc<str>,
    /// `None` until `DRIVE_PUBLISH_ROOT` is set.
    drive: Option<Arc<Drive>>,
}

#[cfg(test)]
impl AppState {
    fn for_test(b2: Option<B2>, auth: Auth) -> Self {
        let conn = Connection::open_in_memory().unwrap();
        db::init(&conn).unwrap();
        Self {
            db: Arc::new(Mutex::new(conn)),
            b2: b2.map(Arc::new),
            soft_limit_bytes: DEFAULT_SOFT_LIMIT_BYTES,
            auth: Arc::new(auth),
            cloudflare: None,
            media_cdn: media::DEFAULT_CDN_URL.into(),
            drive: None,
        }
    }
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    db: &'static str,
}

async fn health(State(AppState { db, .. }): State<AppState>) -> (StatusCode, Json<Health>) {
    // SQLite calls block, so they run off the async workers.
    let connected = tokio::task::spawn_blocking(move || {
        db.lock()
            .is_ok_and(|conn| conn.query_row("SELECT 1", [], |_| Ok(())).is_ok())
    })
    .await
    .unwrap_or(false);

    let (code, status, db) = if connected {
        (StatusCode::OK, "ok", "connected")
    } else {
        (StatusCode::SERVICE_UNAVAILABLE, "error", "disconnected")
    };
    (code, Json(Health { status, db }))
}

/// Vite puts a content hash in every file name under /assets, so a file that
/// was found can be cached for good. Misses must not be.
async fn cache_assets(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let status = response.status();
    if status.is_success() || status == StatusCode::NOT_MODIFIED {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    response
}

/// HTML names the hashed assets, so browsers must revalidate it after a deploy.
async fn revalidate_html(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let is_html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|value| value.as_bytes().starts_with(b"text/html"));
    if is_html {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    response
}

/// Everything under /api/admin needs a signed-in admin, except what the auth
/// router adds after the check.
fn admin_router(state: &AppState) -> Router<AppState> {
    routes::admin_media::router()
        .merge(drive_sync::router())
        .route_layer(from_fn_with_state(state.clone(), auth::require_admin))
        .merge(auth::router())
}

fn app(state: AppState, static_dir: &Path) -> Router {
    let assets = Router::new()
        .fallback_service(ServeDir::new(static_dir.join("assets")))
        .layer(from_fn(cache_assets));

    // /gallery answers with gallery/index.html directly. A redirect to
    // /gallery/ would disagree with the canonical URLs.
    let pages = ServeDir::new(static_dir).redirect_to_trailing_slash(false);

    // Client galleries are rendered in the browser; they all get one shell.
    let share = static_dir.join("share/_/index.html");
    let share = if share.is_file() {
        share
    } else {
        static_dir.join("index.html")
    };

    let router = Router::new()
        .route("/api/health", get(health))
        .merge(routes::public_portfolio::router())
        .merge(routes::share::router())
        .route_service("/share/{slug}", ServeFile::new(share))
        .nest("/api/admin", admin_router(&state))
        // Unknown API paths are errors, not pages.
        .route("/api/{*path}", any(|| async { StatusCode::NOT_FOUND }))
        .nest_service("/assets", assets);

    let not_found = ["404.html", "404/index.html"]
        .map(|name| static_dir.join(name))
        .into_iter()
        .find(|path| path.is_file());
    let router = match not_found {
        Some(page) => router.fallback_service(pages.not_found_service(ServeFile::new(page))),
        None => {
            router.fallback_service(pages.fallback(ServeFile::new(static_dir.join("index.html"))))
        }
    };

    router
        .layer(from_fn(revalidate_html))
        .layer(from_fn_with_state(
            state.clone(),
            middleware::headers::apply,
        ))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Resolves on Ctrl+C (SIGINT) or, on Unix, SIGTERM.
async fn shutdown_signal() {
    let interrupt = async {
        tokio::signal::ctrl_c()
            .await
            .expect("cannot listen for SIGINT");
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        signal(SignalKind::terminate())
            .expect("cannot listen for SIGTERM")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
    tracing::info!("shutting down");
}

/// Reads an optional setting, falling back to `default` when unset or empty.
fn setting(name: &str, default: &str) -> String {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

// Two workers: the VPS is shared and this service is mostly waiting on I/O.
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Box<dyn Error>> {
    // A missing .env is normal: production sets real environment variables.
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=info")),
        )
        .init();

    let port: u16 = setting("PORT", "8080").parse()?;
    // Loopback by default: a reverse proxy is expected in front.
    let host: IpAddr = setting("HOST", &Ipv4Addr::LOCALHOST.to_string()).parse()?;
    let db_path = PathBuf::from(setting("DB_PATH", "./data/portfolio.db"));
    let static_dir = PathBuf::from(setting("STATIC_DIR", "../dist"));

    if !static_dir.join("index.html").is_file() {
        tracing::warn!(
            "no index.html in {}: run `npm run build` first",
            static_dir.display()
        );
    }

    let b2 = B2::from_env()?.map(Arc::new);
    if b2.is_none() {
        tracing::warn!("B2 is not configured: uploads and deletes are disabled");
    }
    let auth = Auth::from_env()?;
    if auth.is_disabled() {
        tracing::warn!("AUTH_MODE is unset: the admin API is disabled");
    }
    let ingest_dir = PathBuf::from(setting("INGEST_DIR", "/tmp/ingest"));
    ingest::sweep(&ingest_dir);
    let state = AppState {
        db: Arc::new(Mutex::new(db::open(&db_path)?)),
        b2,
        soft_limit_bytes: setting("B2_SOFT_LIMIT_BYTES", &DEFAULT_SOFT_LIMIT_BYTES.to_string())
            .parse()?,
        auth: Arc::new(auth),
        cloudflare: Cloudflare::from_env(),
        media_cdn: setting("MEDIA_CDN_URL", media::DEFAULT_CDN_URL)
            .trim_end_matches('/')
            .into(),
        drive: Drive::from_env(ingest_dir),
    };
    match Backup::from_env(&db_path)? {
        Some(backup) => {
            tokio::spawn(backup.run_daily());
        }
        None => tracing::warn!("B2_BACKUP_BUCKET is unset: the database is not backed up"),
    }
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(host, port)).await?;
    tracing::info!("listening on http://{}", listener.local_addr()?);

    // The peer address is what login attempts are limited by.
    let service = app(state, &static_dir).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, service)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::body::{Body, to_bytes};
    use tower::ServiceExt;

    use super::*;

    /// A throwaway copy of the shape `npm run build` produces.
    struct Site(PathBuf);

    impl Site {
        fn new() -> Self {
            let dir = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            fs::create_dir_all(dir.join("assets")).unwrap();
            fs::create_dir_all(dir.join("gallery")).unwrap();
            fs::write(dir.join("index.html"), "home").unwrap();
            fs::write(dir.join("gallery/index.html"), "gallery").unwrap();
            fs::write(dir.join("assets/app-abc123.js"), "js").unwrap();
            Self(dir)
        }

        async fn get(&self, uri: &str) -> (StatusCode, Option<String>, String) {
            let state = AppState::for_test(None, Auth::disabled());
            let response = app(state, &self.0)
                .oneshot(Request::get(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();

            let status = response.status();
            let cache = response
                .headers()
                .get(header::CACHE_CONTROL)
                .map(|value| value.to_str().unwrap().to_owned());
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            (status, cache, String::from_utf8(body.to_vec()).unwrap())
        }
    }

    impl Drop for Site {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn health_returns_200() {
        let (status, _, body) = Site::new().get("/api/health").await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "status": "ok", "db": "connected" })
        );
    }

    #[tokio::test]
    async fn serves_prerendered_pages_without_redirecting() {
        let site = Site::new();
        for uri in ["/gallery", "/gallery/", "/gallery?category=haldi"] {
            let (status, cache, body) = site.get(uri).await;
            assert_eq!(
                (status, body.as_str()),
                (StatusCode::OK, "gallery"),
                "{uri}"
            );
            assert_eq!(cache.as_deref(), Some("no-cache"), "{uri}");
        }
    }

    #[tokio::test]
    async fn unknown_routes_fall_back_to_index() {
        let (status, _, body) = Site::new().get("/no/such/page").await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "home"));
    }

    #[tokio::test]
    async fn unknown_routes_use_404_html_when_present() {
        let site = Site::new();
        fs::write(site.0.join("404.html"), "missing").unwrap();

        let (status, _, body) = site.get("/no/such/page").await;
        assert_eq!((status, body.as_str()), (StatusCode::NOT_FOUND, "missing"));
    }

    #[tokio::test]
    async fn only_assets_that_exist_are_immutable() {
        let site = Site::new();

        let (status, cache, _) = site.get("/assets/app-abc123.js").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            cache.as_deref(),
            Some("public, max-age=31536000, immutable")
        );

        let (status, cache, _) = site.get("/assets/gone.js").await;
        assert_eq!((status, cache), (StatusCode::NOT_FOUND, None));
    }

    #[tokio::test]
    async fn unknown_api_paths_are_not_pages() {
        let (status, _, _) = Site::new().get("/api/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
