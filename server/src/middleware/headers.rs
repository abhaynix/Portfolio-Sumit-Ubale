//! The redirects and response headers the site had on Netlify.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::AppState;

const HOST: &str = "supf.in";

/// `(old path, new path)`.
const REDIRECTS: &[(&str, &str)] = &[
    ("/index.html", "/"),
    ("/pages/gallery.html", "/gallery"),
    ("/pages/albums.html", "/albums"),
    ("/pages/portfolio.html", "/portfolio"),
    (
        "/pages/wedding-photographer-shrigonda.html",
        "/wedding-photographer-shrigonda",
    ),
    (
        "/pages/pre-wedding-shoot-ahilyanagar.html",
        "/pre-wedding-shoot-ahilyanagar",
    ),
    (
        "/pages/candid-photographer-maharashtra.html",
        "/candid-photographer-maharashtra",
    ),
    (
        "/pages/cinematic-wedding-films-maharashtra.html",
        "/cinematic-wedding-films-maharashtra",
    ),
    ("/pages", "/portfolio"),
    ("/services", "/service/weddings"),
    ("/shrigonda", "/wedding-photographer-shrigonda"),
    ("/prewedding", "/pre-wedding-shoot-ahilyanagar"),
    ("/candid", "/candid-photographer-maharashtra"),
    ("/films", "/cinematic-wedding-films-maharashtra"),
];

fn with_query(path: &str, query: &str) -> String {
    if query.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{query}")
    }
}

/// `/pages/service.html?service=x` became `/service/x`.
fn service(query: &str) -> String {
    let pairs: Vec<&str> = query.split('&').filter(|pair| !pair.is_empty()).collect();
    let value = |name: &str| {
        pairs
            .iter()
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    let slug = value("service")
        .or_else(|| value("s"))
        .filter(|slug| crate::b2::is_valid_slug(slug))
        .unwrap_or("weddings");
    let rest: Vec<&str> = pairs
        .iter()
        .copied()
        .filter(|pair| !pair.starts_with("service=") && !pair.starts_with("s="))
        .collect();
    with_query(&format!("/service/{slug}"), &rest.join("&"))
}

/// Where a request should go instead, if anywhere.
fn redirect(host: &str, proto: &str, path: &str, query: &str) -> Option<String> {
    let host = host.split(':').next().unwrap_or_default();
    if host.eq_ignore_ascii_case("www.supf.in")
        || (host.eq_ignore_ascii_case(HOST) && proto == "http")
    {
        return Some(format!("https://{HOST}{}", with_query(path, query)));
    }
    // A trailing slash does not change which rule applies.
    let trimmed = path.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() { "/" } else { trimmed };
    if trimmed == "/pages/service.html" {
        return Some(service(query));
    }
    if let Some((_, to)) = REDIRECTS.iter().find(|(from, _)| *from == trimmed) {
        return Some(with_query(to, query));
    }
    trimmed
        .starts_with("/pages/")
        .then(|| with_query("/", query))
}

fn content_security_policy(cdn: &str) -> String {
    format!(
        "default-src 'self'; script-src 'self' 'unsafe-inline'; \
         style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; \
         img-src 'self' data: blob: {cdn} https://res.cloudinary.com; \
         media-src 'self' blob: {cdn}; font-src 'self' https://fonts.gstatic.com; \
         connect-src 'self' https://formsubmit.co https://*.backblazeb2.com; \
         frame-src https://www.youtube-nocookie.com https://player.vimeo.com; \
         frame-ancestors 'none';"
    )
}

fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(HeaderName::from_static(name), value);
    }
}

fn is_under(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Per-path caching. `None` leaves what the handler chose.
fn cache_control(path: &str, ok: bool) -> Option<&'static str> {
    if is_under(path, "/admin") || is_under(path, "/share") || is_under(path, "/api/share") {
        return Some("no-store");
    }
    if !ok {
        return None;
    }
    if path.starts_with("/images/") || path.ends_with(".woff2") {
        Some("public, max-age=31536000, immutable")
    } else if path.starts_with("/favicon.") {
        Some("public, max-age=604800")
    } else if path.starts_with("/data/") {
        Some("public, max-age=3600, stale-while-revalidate=86400")
    } else if matches!(path, "/sitemap.xml" | "/robots.txt" | "/site.webmanifest") {
        Some("public, max-age=86400")
    } else {
        None
    }
}

pub async fn apply(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    // Finished before the await: a borrowed request is not `Send`.
    let target = {
        let text = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
        };
        redirect(
            text("host"),
            text("x-forwarded-proto"),
            &path,
            request.uri().query().unwrap_or_default(),
        )
    };

    let mut response = match target {
        Some(to) => (StatusCode::MOVED_PERMANENTLY, [(header::LOCATION, to)]).into_response(),
        None => next.run(request).await,
    };
    let status = response.status();
    let ok = status.is_success() || status == StatusCode::NOT_MODIFIED;
    let headers = response.headers_mut();

    set(headers, "x-frame-options", "SAMEORIGIN");
    set(headers, "x-xss-protection", "1; mode=block");
    set(headers, "x-content-type-options", "nosniff");
    set(
        headers,
        "referrer-policy",
        "strict-origin-when-cross-origin",
    );
    set(
        headers,
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()",
    );
    set(headers, "x-dns-prefetch-control", "on");
    // Netlify sent this itself.
    set(headers, "strict-transport-security", "max-age=31536000");
    set(
        headers,
        "content-security-policy",
        &content_security_policy(&state.media_cdn),
    );

    if let Some(value) = cache_control(&path, ok) {
        set(headers, "cache-control", value);
    }
    if is_under(&path, "/admin")
        || is_under(&path, "/share")
        || is_under(&path, "/api/share")
        || is_under(&path, "/api/admin")
    {
        set(headers, "x-robots-tag", "noindex, nofollow");
    }
    if ok && path == "/site.webmanifest" {
        set(headers, "content-type", "application/manifest+json");
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every rule that was in netlify.toml.
    #[test]
    fn netlify_redirects_are_preserved() {
        for (from, query, to) in [
            ("/index.html", "", "/"),
            ("/pages/gallery.html", "", "/gallery"),
            (
                "/pages/gallery.html",
                "category=haldi",
                "/gallery?category=haldi",
            ),
            ("/pages/albums.html", "", "/albums"),
            ("/pages/portfolio.html", "", "/portfolio"),
            (
                "/pages/service.html",
                "service=cinematics",
                "/service/cinematics",
            ),
            (
                "/pages/service.html",
                "s=weddings&x=1",
                "/service/weddings?x=1",
            ),
            ("/pages/service.html", "", "/service/weddings"),
            (
                "/pages/service.html",
                "service=//evil.com",
                "/service/weddings",
            ),
            (
                "/pages/wedding-photographer-shrigonda.html",
                "",
                "/wedding-photographer-shrigonda",
            ),
            (
                "/pages/pre-wedding-shoot-ahilyanagar.html",
                "",
                "/pre-wedding-shoot-ahilyanagar",
            ),
            (
                "/pages/candid-photographer-maharashtra.html",
                "",
                "/candid-photographer-maharashtra",
            ),
            (
                "/pages/cinematic-wedding-films-maharashtra.html",
                "",
                "/cinematic-wedding-films-maharashtra",
            ),
            ("/pages/", "", "/portfolio"),
            ("/pages/anything/else", "", "/"),
            ("/services", "", "/service/weddings"),
            ("/shrigonda", "", "/wedding-photographer-shrigonda"),
            ("/prewedding", "", "/pre-wedding-shoot-ahilyanagar"),
            ("/candid/", "", "/candid-photographer-maharashtra"),
            ("/films", "", "/cinematic-wedding-films-maharashtra"),
        ] {
            assert_eq!(
                redirect(HOST, "https", from, query).as_deref(),
                Some(to),
                "{from}?{query}"
            );
        }
    }

    #[test]
    fn forces_https_and_the_bare_domain() {
        for (host, proto) in [
            ("supf.in", "http"),
            ("www.supf.in", "http"),
            ("www.supf.in", "https"),
        ] {
            assert_eq!(
                redirect(host, proto, "//evil.com/a", "b=1").as_deref(),
                Some("https://supf.in//evil.com/a?b=1"),
                "{host} {proto}"
            );
        }
        // The health check and local runs are left alone.
        for (host, proto) in [
            ("supf.in", "https"),
            ("127.0.0.1:3000", ""),
            ("localhost", "http"),
        ] {
            assert_eq!(redirect(host, proto, "/gallery", ""), None);
        }
    }
}
