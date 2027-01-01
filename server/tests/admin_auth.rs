//! Runs the real binary and talks to it over HTTP.

use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Stdio},
};

use argon2::{
    Argon2, PasswordHasher,
    password_hash::{SaltString, rand_core::OsRng},
};
use reqwest::{Client, Response, StatusCode, header};

const PASSWORD: &str = "correct horse battery staple";

struct Server {
    child: Child,
    url: String,
    dir: PathBuf,
    http: Client,
}

impl Server {
    fn start(settings: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let hash = Argon2::default()
            .hash_password(PASSWORD.as_bytes(), &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string();

        // A clean environment and directory, so no local .env leaks in.
        let mut child = Command::new(env!("CARGO_BIN_EXE_portfolio-server"))
            .current_dir(&dir)
            .env_clear()
            .env("PORT", "0")
            .env("DB_PATH", dir.join("test.db"))
            .env("RUST_LOG", "info")
            .env("AUTH_MODE", "password")
            .env("ADMIN_PASSWORD_HASH", hash)
            .env("SESSION_SECRET", "s".repeat(32))
            .envs(settings.iter().copied())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();

        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let url = lines
            .by_ref()
            .map(Result::unwrap)
            .find_map(|line| {
                let start = line.find("listening on ")? + "listening on ".len();
                Some(line[start..].trim_end_matches("\u{1b}[0m").to_owned())
            })
            .expect("server did not start");
        // Keep the pipe drained so logging never blocks the server.
        std::thread::spawn(move || lines.for_each(drop));

        Self {
            child,
            url,
            dir,
            http: Client::new(),
        }
    }

    async fn login(&self, password: &str, ip: Option<&str>) -> Response {
        let mut request = self
            .http
            .post(format!("{}/api/admin/login", self.url))
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::json!({ "password": password }).to_string());
        if let Some(ip) = ip {
            request = request.header("cf-connecting-ip", ip);
        }
        request.send().await.unwrap()
    }

    async fn albums(&self, cookie: Option<&str>) -> StatusCode {
        let mut request = self.http.get(format!("{}/api/admin/albums", self.url));
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        request.send().await.unwrap().status()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[tokio::test]
async fn every_admin_route_needs_a_session() {
    let server = Server::start(&[]);
    assert_eq!(server.albums(None).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        server.albums(Some("sup_admin=9999999999.forged")).await,
        StatusCode::UNAUTHORIZED
    );

    for (method, path) in [
        ("POST", "albums"),
        ("DELETE", "albums/x"),
        ("GET", "media"),
        ("POST", "media/presign"),
        ("POST", "media/commit"),
        ("DELETE", "media/x"),
        ("GET", "storage"),
    ] {
        let url = format!("{}/api/admin/{path}", server.url);
        let response = server
            .http
            .request(method.parse().unwrap(), url)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn login_sets_a_strict_cookie_that_grants_access() {
    let server = Server::start(&[]);
    let response = server.login(PASSWORD, None).await;
    assert_eq!(response.status(), StatusCode::OK);

    let set_cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    for flag in [
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=28800",
    ] {
        assert!(set_cookie.contains(flag), "{flag}: {set_cookie}");
    }
    let cookie = set_cookie.split(';').next().unwrap();
    assert!(cookie.starts_with("sup_admin="));
    assert_eq!(server.albums(Some(cookie)).await, StatusCode::OK);

    let logout = server
        .http
        .post(format!("{}/api/admin/logout", server.url))
        .send()
        .await
        .unwrap();
    assert!(
        logout.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
}

#[tokio::test]
async fn sixth_failed_login_is_limited() {
    let server = Server::start(&[]);
    // A success in between does not count as a failure.
    assert_eq!(server.login(PASSWORD, None).await.status(), StatusCode::OK);
    for _ in 0..5 {
        let response = server.login("wrong", None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let response = server.login("wrong", None).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    let wait: u64 = response.headers()[header::RETRY_AFTER]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=900).contains(&wait), "{wait}");

    // The right password is refused too, and a forged header changes nothing.
    for ip in [None, Some("203.0.113.5")] {
        let response = server.login(PASSWORD, ip).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}

#[tokio::test]
async fn behind_cloudflare_each_client_has_its_own_limit() {
    let server = Server::start(&[("TRUST_CF_PROXY", "true")]);
    for _ in 0..5 {
        server.login("wrong", Some("203.0.113.1")).await;
    }
    let blocked = server.login(PASSWORD, Some("203.0.113.1")).await;
    assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
    let other = server.login(PASSWORD, Some("203.0.113.2")).await;
    assert_eq!(other.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_admin_api_is_closed_when_unconfigured() {
    let server = Server::start(&[("AUTH_MODE", "")]);
    assert_eq!(server.albums(None).await, StatusCode::SERVICE_UNAVAILABLE);
    let login = server.login(PASSWORD, None).await;
    assert_eq!(login.status(), StatusCode::SERVICE_UNAVAILABLE);
}
