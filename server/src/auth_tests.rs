use std::sync::atomic::{AtomicUsize, Ordering};

use jsonwebtoken::{EncodingKey, Header};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};

use super::*;

const ISSUER: &str = "https://team.cloudflareaccess.com";

#[test]
fn sessions_reject_tampering_expiry_and_other_keys() {
    let secret = [7u8; 32];
    let later = Utc::now().timestamp() + 60;
    let value = session_value(&secret, "hash", later);

    assert!(valid_session(&value, &secret, "hash"));
    assert!(!valid_session(&value, &[8u8; 32], "hash"));
    assert!(!valid_session(&value, &secret, "new-password-hash"));
    let (_, tag) = value.split_once('.').unwrap();
    assert!(!valid_session(
        &format!("{}.{tag}", later + 1),
        &secret,
        "hash"
    ));
    for bad in ["", ".", "1", "1.x"] {
        assert!(!valid_session(bad, &secret, "hash"), "{bad}");
    }
    let expired = session_value(&secret, "hash", Utc::now().timestamp() - 1);
    assert!(!valid_session(&expired, &secret, "hash"));
}

#[test]
fn limiter_window_slides() {
    let limiter = Limiter::default();
    let ip: IpAddr = "203.0.113.1".parse().unwrap();
    let start = Instant::now();
    let minute = Duration::from_secs(60);

    for i in 0..5 {
        assert_eq!(limiter.reserve(ip, start + minute * i), Ok(()));
    }
    assert_eq!(limiter.reserve(ip, start + minute * 5), Err(minute * 10));
    // Only the oldest attempt has left the window.
    assert_eq!(limiter.reserve(ip, start + WINDOW), Ok(()));
    assert_eq!(limiter.reserve(ip, start + WINDOW), Err(minute));
}

#[test]
fn limiter_groups_ipv6_by_64_and_stays_bounded() {
    let limiter = Limiter::default();
    let now = Instant::now();
    for i in 1..=5 {
        let ip = format!("2001:db8::{i}").parse().unwrap();
        assert!(limiter.reserve(ip, now).is_ok());
    }
    assert!(
        limiter
            .reserve("2001:db8::99".parse().unwrap(), now)
            .is_err()
    );
    assert!(
        limiter
            .reserve("2001:db8:0:1::1".parse().unwrap(), now)
            .is_ok()
    );

    for i in 0..MAX_TRACKED_IPS as u32 + 10 {
        let _ = limiter.reserve(IpAddr::V4(Ipv4Addr::from(i)), now);
    }
    assert!(limiter.0.lock().unwrap().len() <= MAX_TRACKED_IPS);
}

#[test]
fn cf_connecting_ip_is_read_only_when_trusted_and_well_formed() {
    let request = |values: &[&str]| {
        let mut builder =
            Request::builder().extension(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1))));
        for value in values {
            builder = builder.header("cf-connecting-ip", *value);
        }
        builder.body(axum::body::Body::empty()).unwrap()
    };
    let peer: IpAddr = "10.0.0.1".parse().unwrap();
    let client: IpAddr = "203.0.113.9".parse().unwrap();
    let trusting = Auth::with_mode(Mode::Disabled, true);

    assert_eq!(trusting.client_ip(&request(&["203.0.113.9"])), client);
    assert_eq!(Auth::disabled().client_ip(&request(&["203.0.113.9"])), peer);
    for values in [
        &[][..],
        &["nonsense"],
        &["203.0.113.9, 1.2.3.4"],
        &["203.0.113.9", "1.2.3.4"],
    ] {
        assert_eq!(trusting.client_ip(&request(values)), peer, "{values:?}");
    }
}

/// Serves a JWKS and counts how often it is asked for.
async fn serve_jwks(jwks: Value) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::<()>::new().fallback(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Json(jwks.clone()))
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, hits)
}

#[tokio::test]
async fn access_tokens_are_checked_against_the_jwks() {
    // Generated per run, so no private key lives in the repository.
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let encode = |bytes: Vec<u8>| URL_SAFE_NO_PAD.encode(bytes);
    let (url, hits) = serve_jwks(json!({ "keys": [{
        "kty": "RSA", "alg": "RS256", "use": "sig", "kid": "k1",
        "n": encode(private.n().to_bytes_be()),
        "e": encode(private.e().to_bytes_be()),
    }]}))
    .await;
    let access = Access::new(url, ISSUER.to_owned(), "aud-tag".to_owned());
    let signing = EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes());

    let sign = |kid: &str, claims: Value| {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(kid.to_owned());
        jsonwebtoken::encode(&header, &claims, &signing).unwrap()
    };
    let now = Utc::now().timestamp();
    let claims = |aud: &str, iss: &str, exp: i64| json!({ "aud": [aud], "iss": iss, "exp": exp });

    let good = sign("k1", claims("aud-tag", ISSUER, now + 600));
    assert_eq!(access.verify(&good).await, Ok(()));

    for token in [
        sign("k1", claims("other-app", ISSUER, now + 600)),
        sign("k1", claims("aud-tag", "https://evil.example", now + 600)),
        sign("k1", claims("aud-tag", ISSUER, now - 600)),
        sign("k1", json!({ "iss": ISSUER, "exp": now + 600 })),
        sign("unknown", claims("aud-tag", ISSUER, now + 600)),
        format!("{}x", good),
        "not-a-token".to_owned(),
    ] {
        assert_eq!(access.verify(&token).await, Err(Denied::Invalid), "{token}");
    }
    // The unknown key id did not cause a second fetch.
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn access_without_keys_is_unavailable() {
    let access = Access::new(
        "http://127.0.0.1:1".to_owned(),
        ISSUER.to_owned(),
        "aud-tag".to_owned(),
    );
    assert!(matches!(access.key("k1").await, Err(Denied::Unavailable)));
}
