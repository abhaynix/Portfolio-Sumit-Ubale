//! Admin authentication: a password with a signed session cookie, or
//! Cloudflare Access. Anything not explicitly allowed is refused.

use std::{
    collections::HashMap,
    env,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::{SaltString, rand_core::OsRng},
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::post,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use serde::Deserialize;
use sha2::Sha256;
use tokio::sync::Semaphore;

use crate::AppState;

const COOKIE_NAME: &str = "sup_admin";
const SESSION_SECS: i64 = 8 * 60 * 60;
const MIN_SECRET_BYTES: usize = 32;

const MAX_FAILURES: usize = 5;
const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Bounds the limiter's memory when failures come from many addresses.
const MAX_TRACKED_IPS: usize = 10_000;
/// Each Argon2 check holds about 19 MiB, and the VPS is shared.
const MAX_PARALLEL_HASHES: usize = 2;

const ACCESS_HEADER: &str = "cf-access-jwt-assertion";
const JWKS_TTL: Duration = Duration::from_secs(60 * 60);
/// Stops made-up key ids from turning into a stream of requests to Cloudflare.
const JWKS_RETRY: Duration = Duration::from_secs(60);

pub struct Auth {
    mode: Mode,
    /// Only set this when nothing but Cloudflare can reach the server.
    trust_cf_proxy: bool,
    limiter: Limiter,
    hashing: Semaphore,
    /// Signs client gallery cookies, whichever admin mode is used.
    share_secret: Option<Vec<u8>>,
    pub share_limiter: Limiter,
}

enum Mode {
    /// `AUTH_MODE` is unset: the admin API answers 503.
    Disabled,
    Password {
        hash: String,
        secret: Vec<u8>,
    },
    CloudflareAccess(Access),
}

impl Auth {
    fn with_mode(mode: Mode, trust_cf_proxy: bool) -> Self {
        Self {
            mode,
            trust_cf_proxy,
            limiter: Limiter::default(),
            hashing: Semaphore::new(MAX_PARALLEL_HASHES),
            share_secret: None,
            share_limiter: Limiter::default(),
        }
    }

    #[cfg(test)]
    pub fn with_share_secret(secret: &[u8]) -> Self {
        let mut auth = Self::disabled();
        auth.share_secret = Some(secret.to_vec());
        auth
    }

    pub fn can_share(&self) -> bool {
        self.share_secret.is_some()
    }

    fn share_mac(&self, album: &str, pin_hash: &str, expires: &str) -> Option<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.share_secret.as_deref()?).ok()?;
        for part in ["share", album, pin_hash, expires] {
            mac.update(part.as_bytes());
            mac.update(b"\0");
        }
        Some(mac)
    }

    /// A cookie value for one album. Changing the PIN invalidates it.
    pub fn share_token(&self, album: &str, pin_hash: &str, expires: i64) -> Option<String> {
        let expires = expires.to_string();
        let tag = self
            .share_mac(album, pin_hash, &expires)?
            .finalize()
            .into_bytes();
        Some(format!("{expires}.{}", URL_SAFE_NO_PAD.encode(tag)))
    }

    pub fn valid_share(&self, value: &str, album: &str, pin_hash: &str) -> bool {
        let Some((expires, tag)) = value.split_once('.') else {
            return false;
        };
        let Ok(tag) = URL_SAFE_NO_PAD.decode(tag) else {
            return false;
        };
        self.share_mac(album, pin_hash, expires)
            .is_some_and(|mac| mac.verify_slice(&tag).is_ok())
            && expires
                .parse::<i64>()
                .is_ok_and(|expires| expires > Utc::now().timestamp())
    }

    /// Checks a password or PIN against its Argon2 hash, a few at a time.
    pub async fn verify_secret(&self, hash: String, secret: String) -> bool {
        let Ok(_permit) = self.hashing.acquire().await else {
            return false;
        };
        tokio::task::spawn_blocking(move || {
            PasswordHash::new(&hash).is_ok_and(|parsed| {
                Argon2::default()
                    .verify_password(secret.as_bytes(), &parsed)
                    .is_ok()
            })
        })
        .await
        .unwrap_or(false)
    }

    pub async fn hash_secret(&self, secret: String) -> Option<String> {
        let _permit = self.hashing.acquire().await.ok()?;
        tokio::task::spawn_blocking(move || {
            Argon2::default()
                .hash_password(secret.as_bytes(), &SaltString::generate(&mut OsRng))
                .ok()
                .map(|hash| hash.to_string())
        })
        .await
        .ok()?
    }

    #[cfg(test)]
    pub fn disabled() -> Self {
        Self::with_mode(Mode::Disabled, false)
    }

    /// A mode that is named but incompletely configured is a startup error.
    pub fn from_env() -> Result<Self, String> {
        let optional = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        let required = |name: &str| optional(name).ok_or_else(|| format!("{name} is not set"));
        let trust_cf_proxy = optional("TRUST_CF_PROXY").is_some_and(|value| value == "true");

        let mode = match optional("AUTH_MODE").as_deref() {
            None => Mode::Disabled,
            Some("password") => {
                let hash = required("ADMIN_PASSWORD_HASH")?;
                if !PasswordHash::new(&hash)
                    .is_ok_and(|parsed| parsed.algorithm.as_str() == "argon2id")
                {
                    // In .env, an unquoted hash loses everything after each `$`.
                    return Err("ADMIN_PASSWORD_HASH is not an Argon2id hash \
                                (single-quote it in .env)"
                        .to_owned());
                }
                let secret = required("SESSION_SECRET")?.into_bytes();
                if secret.len() < MIN_SECRET_BYTES {
                    return Err(format!(
                        "SESSION_SECRET must be at least {MIN_SECRET_BYTES} bytes"
                    ));
                }
                Mode::Password { hash, secret }
            }
            Some("cloudflare_access") => {
                let domain = required("CF_ACCESS_TEAM_DOMAIN")?;
                let domain = domain.trim_start_matches("https://").trim_end_matches('/');
                Mode::CloudflareAccess(Access::new(
                    format!("https://{domain}/cdn-cgi/access/certs"),
                    format!("https://{domain}"),
                    required("CF_ACCESS_AUD")?,
                ))
            }
            Some(other) => {
                return Err(format!(
                    "AUTH_MODE must be password or cloudflare_access, not {other}"
                ));
            }
        };
        let mut auth = Self::with_mode(mode, trust_cf_proxy);
        if let Some(secret) = optional("SESSION_SECRET") {
            if secret.len() < MIN_SECRET_BYTES {
                return Err(format!(
                    "SESSION_SECRET must be at least {MIN_SECRET_BYTES} bytes"
                ));
            }
            auth.share_secret = Some(secret.into_bytes());
        }
        Ok(auth)
    }

    pub fn is_disabled(&self) -> bool {
        matches!(self.mode, Mode::Disabled)
    }

    pub fn client_ip(&self, request: &Request) -> IpAddr {
        let peer = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |info| info.0.ip());
        if !self.trust_cf_proxy {
            return peer;
        }
        // Cloudflare sends exactly one. Anything else is not from Cloudflare.
        let mut values = request.headers().get_all("cf-connecting-ip").iter();
        match (values.next(), values.next()) {
            (Some(value), None) => value
                .to_str()
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(peer),
            _ => peer,
        }
    }
}

// ---------------------------------------------------------------- responses

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

// ---------------------------------------------------------------- middleware

/// Lets a request through only with a valid session or Access token.
pub async fn require_admin(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let refused = match &state.auth.mode {
        Mode::Disabled => Some(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "admin access is not configured",
        )),
        Mode::Password { hash, secret } => (!has_session(request.headers(), hash, secret))
            .then(|| error(StatusCode::UNAUTHORIZED, "not signed in")),
        Mode::CloudflareAccess(access) => {
            let token = request
                .headers()
                .get(ACCESS_HEADER)
                .and_then(|value| value.to_str().ok());
            match token {
                None => Some(error(StatusCode::UNAUTHORIZED, "not signed in")),
                Some(token) => match access.verify(token).await {
                    Ok(()) => None,
                    Err(Denied::Invalid) => Some(error(StatusCode::UNAUTHORIZED, "not signed in")),
                    Err(Denied::Unavailable) => Some(error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "cannot reach Cloudflare Access",
                    )),
                },
            }
        }
    };
    no_store(match refused {
        Some(response) => response,
        None => next.run(request).await,
    })
}

// ---------------------------------------------------------------- sessions

/// The password hash is signed too, so changing the password ends every session.
fn session_mac(secret: &[u8], hash: &str, expires: &str) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("HMAC takes any key length");
    for part in [hash, ".", expires] {
        mac.update(part.as_bytes());
    }
    mac
}

fn session_value(secret: &[u8], hash: &str, expires: i64) -> String {
    let expires = expires.to_string();
    let tag = session_mac(secret, hash, &expires).finalize().into_bytes();
    format!("{expires}.{}", URL_SAFE_NO_PAD.encode(tag))
}

fn valid_session(value: &str, secret: &[u8], hash: &str) -> bool {
    let Some((expires, tag)) = value.split_once('.') else {
        return false;
    };
    let Ok(tag) = URL_SAFE_NO_PAD.decode(tag) else {
        return false;
    };
    // `verify_slice` compares in constant time.
    session_mac(secret, hash, expires)
        .verify_slice(&tag)
        .is_ok()
        && expires
            .parse::<i64>()
            .is_ok_and(|expires| expires > Utc::now().timestamp())
}

fn has_session(headers: &HeaderMap, hash: &str, secret: &[u8]) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .any(|(name, value)| name == COOKIE_NAME && valid_session(value, secret, hash))
}

fn cookie(value: &str, max_age: i64) -> String {
    format!("{COOKIE_NAME}={value}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age}")
}

// ---------------------------------------------------------------- rate limit

/// Failed logins per client in a sliding window, kept in memory.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<IpAddr, Vec<Instant>>>);

/// An IPv6 client usually holds a whole /64, so that is what gets limited.
fn limit_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(ip) => IpAddr::V6(Ipv6Addr::from_bits(ip.to_bits() & (!0 << 64))),
        ip => ip,
    }
}

impl Limiter {
    /// Counts an attempt as failed before the password is checked, so parallel
    /// requests cannot all slip through. `Err` is how long to wait.
    pub fn reserve(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        let mut clients = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let key = limit_key(ip);
        let fresh = |at: &Instant| now.saturating_duration_since(*at) < WINDOW;

        if clients.len() >= MAX_TRACKED_IPS && !clients.contains_key(&key) {
            clients.retain(|_, attempts| attempts.iter().any(fresh));
            if clients.len() >= MAX_TRACKED_IPS {
                let stalest = clients
                    .iter()
                    .min_by_key(|(_, attempts)| attempts.last().copied())
                    .map(|(ip, _)| *ip);
                if let Some(stalest) = stalest {
                    clients.remove(&stalest);
                }
            }
        }

        let attempts = clients.entry(key).or_default();
        attempts.retain(fresh);
        if attempts.len() >= MAX_FAILURES {
            return Err(WINDOW - now.saturating_duration_since(attempts[0]));
        }
        attempts.push(now);
        Ok(())
    }

    /// Takes back a reservation that turned out not to be a failure.
    pub fn release(&self, ip: IpAddr, at: Instant) {
        let mut clients = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(attempts) = clients.get_mut(&limit_key(ip))
            && let Some(index) = attempts.iter().position(|attempt| *attempt == at)
        {
            attempts.remove(index);
        }
    }
}

// ---------------------------------------------------------------- login

/// The two routes that work without a session.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/login", post(login))
        .route("/logout", post(logout))
        .layer(DefaultBodyLimit::max(4096))
}

#[derive(Deserialize)]
struct Login {
    password: String,
}

async fn login(State(state): State<AppState>, request: Request) -> Response {
    no_store(try_login(state.auth, request).await)
}

async fn try_login(auth: Arc<Auth>, request: Request) -> Response {
    let (hash, secret) = match &auth.mode {
        Mode::Password { hash, secret } => (hash.clone(), secret),
        Mode::Disabled => {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "admin access is not configured",
            );
        }
        Mode::CloudflareAccess(_) => {
            return error(StatusCode::NOT_FOUND, "sign in through Cloudflare Access");
        }
    };

    let ip = auth.client_ip(&request);
    let now = Instant::now();
    if let Err(wait) = auth.limiter.reserve(ip, now) {
        let mut response = error(StatusCode::TOO_MANY_REQUESTS, "too many failed attempts");
        let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        return response;
    }

    // JSON only: a cross-site form cannot send it without a preflight.
    let Ok(Json(body)) =
        <Json<Login> as axum::extract::FromRequest<()>>::from_request(request, &()).await
    else {
        return error(StatusCode::BAD_REQUEST, "invalid request");
    };

    if !auth.verify_secret(hash.clone(), body.password).await {
        tracing::warn!("failed admin login from {ip}");
        return error(StatusCode::UNAUTHORIZED, "incorrect password");
    }

    auth.limiter.release(ip, now);
    let value = session_value(secret, &hash, Utc::now().timestamp() + SESSION_SECS);
    (
        [(header::SET_COOKIE, cookie(&value, SESSION_SECS))],
        Json(serde_json::json!({ "ok": true })),
    )
        .into_response()
}

/// Clears the cookie. An Access session ends at Cloudflare instead.
async fn logout() -> Response {
    no_store(
        (
            [(header::SET_COOKIE, cookie("", 0))],
            Json(serde_json::json!({ "ok": true })),
        )
            .into_response(),
    )
}

// ---------------------------------------------------------------- Cloudflare Access

struct Access {
    certs_url: String,
    issuer: String,
    audience: String,
    http: reqwest::Client,
    keys: tokio::sync::Mutex<Keys>,
}

#[derive(Default)]
struct Keys {
    set: Option<JwkSet>,
    fetched: Option<Instant>,
    attempted: Option<Instant>,
}

#[derive(Debug, PartialEq)]
enum Denied {
    Invalid,
    /// There are no keys to check against.
    Unavailable,
}

impl Access {
    fn new(certs_url: String, issuer: String, audience: String) -> Self {
        Self {
            certs_url,
            issuer,
            audience,
            http: reqwest::Client::new(),
            keys: Default::default(),
        }
    }

    async fn fetch(&self) -> Result<JwkSet, String> {
        let response = self
            .http
            .get(&self.certs_url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| error.to_string())?;
        let body = response.bytes().await.map_err(|error| error.to_string())?;
        serde_json::from_slice(&body).map_err(|error| error.to_string())
    }

    /// The signing key for `kid`, refetching when it is unknown or stale.
    async fn key(&self, kid: &str) -> Result<DecodingKey, Denied> {
        let mut keys = self.keys.lock().await;
        let known = keys.set.as_ref().is_some_and(|set| set.find(kid).is_some());
        let stale = keys.fetched.is_none_or(|at| at.elapsed() >= JWKS_TTL);
        if (!known || stale) && keys.attempted.is_none_or(|at| at.elapsed() >= JWKS_RETRY) {
            keys.attempted = Some(Instant::now());
            match self.fetch().await {
                Ok(set) => {
                    keys.set = Some(set);
                    keys.fetched = Some(Instant::now());
                }
                // Keys already held stay usable.
                Err(error) => tracing::error!("cannot fetch Access keys: {error}"),
            }
        }
        let set = keys.set.as_ref().ok_or(Denied::Unavailable)?;
        let jwk = set.find(kid).ok_or(Denied::Invalid)?;
        DecodingKey::from_jwk(jwk).map_err(|_| Denied::Invalid)
    }

    async fn verify(&self, token: &str) -> Result<(), Denied> {
        let header = jsonwebtoken::decode_header(token).map_err(|_| Denied::Invalid)?;
        let kid = header.kid.ok_or(Denied::Invalid)?;
        let key = self.key(&kid).await?;

        // Only RS256, whatever the token claims to use.
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_audience(&[&self.audience]);
        validation.set_issuer(&[&self.issuer]);
        validation.set_required_spec_claims(&["exp", "aud", "iss"]);
        validation.validate_nbf = true;
        jsonwebtoken::decode::<serde_json::Value>(token, &key, &validation)
            .map(|_| ())
            .map_err(|_| Denied::Invalid)
    }
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
