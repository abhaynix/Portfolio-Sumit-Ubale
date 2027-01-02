//! Backblaze B2 through its S3-compatible API: object keys, presigned uploads
//! and deletes.

use std::{env, error::Error, fmt, time::Duration};

use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use tokio::task::JoinSet;
use uuid::Uuid;

/// How long an upload URL stays valid.
pub const UPLOAD_URL_SECS: u64 = 600;

/// Keys are unique and never rewritten, so browsers may keep them forever.
pub const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// How many deletes are in flight at once when an album goes.
const PARALLEL_DELETES: usize = 8;

/// Lifetime of the URLs this server signs and then calls itself.
const INTERNAL_URL: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub enum B2Error {
    InvalidKey,
    Request(reqwest::Error),
    Rejected(String),
}

impl fmt::Display for B2Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey => f.write_str("invalid object key"),
            Self::Request(error) => write!(f, "B2 request failed: {error}"),
            Self::Rejected(reason) => write!(f, "B2 rejected the request: {reason}"),
        }
    }
}

impl Error for B2Error {}

impl From<reqwest::Error> for B2Error {
    fn from(error: reqwest::Error) -> Self {
        // The URL carries a signature: keep it out of the logs.
        Self::Request(error.without_url())
    }
}

/// The content type for an allowed file extension. This is the whole allowlist.
pub fn content_type_for(extension: &str) -> Option<&'static str> {
    match extension {
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "mp4" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        _ => None,
    }
}

/// Lowercase letters, digits and inner hyphens: safe as one path segment.
pub fn is_valid_slug(slug: &str) -> bool {
    (1..=64).contains(&slug.len())
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Accepts only `thumbs|display/<slug>/<uuid>.<allowed extension>`, which
/// leaves no room for traversal, extra segments or encoded characters.
pub fn is_valid_key(key: &str) -> bool {
    let mut parts = key.split('/');
    let (Some(area), Some(slug), Some(file), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Some((name, extension)) = file.split_once('.') else {
        return false;
    };
    matches!(area, "thumbs" | "display")
        && is_valid_slug(slug)
        && content_type_for(extension).is_some()
        && Uuid::try_parse(name).is_ok_and(|id| id.to_string() == name)
}

/// A new key with a 128-bit random name, so it cannot be guessed.
pub fn new_key(area: &str, slug: &str, extension: &str) -> Option<String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).expect("the operating system has no randomness");
    let key = format!("{area}/{slug}/{}.{extension}", Uuid::from_bytes(random));
    is_valid_key(&key).then_some(key)
}

pub struct B2 {
    bucket: Bucket,
    credentials: Credentials,
    http: reqwest::Client,
}

impl B2 {
    pub fn new(
        endpoint: &str,
        region: &str,
        bucket: &str,
        key_id: &str,
        app_key: &str,
    ) -> Result<Self, Box<dyn Error>> {
        // The console shows the endpoint as a bare host name.
        let endpoint = if endpoint.contains("://") {
            endpoint.to_owned()
        } else {
            format!("https://{endpoint}")
        };
        let bucket = Bucket::new(
            endpoint.parse()?,
            UrlStyle::Path,
            bucket.to_owned(),
            region.to_owned(),
        )?;
        Ok(Self {
            bucket,
            credentials: Credentials::new(key_id.to_owned(), app_key.to_owned()),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()?,
        })
    }

    /// `None` when no B2 variable is set; an error when only some are.
    pub fn from_env() -> Result<Option<Self>, Box<dyn Error>> {
        const NAMES: [&str; 5] = [
            "B2_ENDPOINT",
            "B2_REGION",
            "B2_BUCKET",
            "B2_KEY_ID",
            "B2_APP_KEY",
        ];
        let values = NAMES.map(|name| env::var(name).unwrap_or_default());
        let missing: Vec<&str> = NAMES
            .iter()
            .zip(&values)
            .filter(|(_, value)| value.is_empty())
            .map(|(name, _)| *name)
            .collect();

        match missing.len() {
            0 => {
                let [endpoint, region, bucket, key_id, app_key] = values;
                Self::new(&endpoint, &region, &bucket, &key_id, &app_key).map(Some)
            }
            // B2_KEY_ID without an endpoint or region means B2 is not set up yet.
            _ if values[0].is_empty() && values[1].is_empty() => Ok(None),
            _ => Err(format!(
                "incomplete B2 configuration, missing {}",
                missing.join(", ")
            )
            .into()),
        }
    }

    /// A presigned PUT. Type, length and cache policy are part of the
    /// signature, so the upload must match them exactly.
    pub fn presign_put(
        &self,
        key: &str,
        content_type: &str,
        content_length: u64,
        expires_secs: u64,
    ) -> Result<String, B2Error> {
        if !is_valid_key(key) {
            return Err(B2Error::InvalidKey);
        }
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        let headers = action.headers_mut();
        headers.insert("cache-control", CACHE_CONTROL);
        headers.insert("content-length", content_length.to_string());
        headers.insert("content-type", content_type.to_owned());
        Ok(action.sign(Duration::from_secs(expires_secs)).into())
    }

    /// Uploads a media object from this server.
    pub async fn put(&self, key: &str, content_type: &str, body: Vec<u8>) -> Result<(), B2Error> {
        if !is_valid_key(key) {
            return Err(B2Error::InvalidKey);
        }
        self.send(key, content_type, Some(CACHE_CONTROL), body)
            .await
    }

    /// Uploads outside the media key space, for backups.
    pub async fn put_private(
        &self,
        key: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<(), B2Error> {
        self.send(key, content_type, None, body).await
    }

    async fn send(
        &self,
        key: &str,
        content_type: &str,
        cache_control: Option<&str>,
        body: Vec<u8>,
    ) -> Result<(), B2Error> {
        let mut action = self.bucket.put_object(Some(&self.credentials), key);
        let headers = action.headers_mut();
        headers.insert("content-type", content_type.to_owned());
        if let Some(value) = cache_control {
            headers.insert("cache-control", value.to_owned());
        }
        let mut request = self
            .http
            .put(action.sign(INTERNAL_URL))
            .header("content-type", content_type)
            .timeout(Duration::from_secs(300))
            .body(body);
        if let Some(value) = cache_control {
            request = request.header("cache-control", value);
        }
        request.send().await?.error_for_status()?;
        Ok(())
    }

    /// The stored size of an object, or `None` if it is not there.
    pub async fn object_size(&self, key: &str) -> Result<Option<u64>, B2Error> {
        if !is_valid_key(key) {
            return Err(B2Error::InvalidKey);
        }
        let url = self
            .bucket
            .head_object(Some(&self.credentials), key)
            .sign(INTERNAL_URL);
        let response = self.http.head(url).send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let response = response.error_for_status()?;
        // `content_length()` describes the (empty) HEAD body, not the object.
        response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .map(Some)
            .ok_or_else(|| B2Error::Rejected("HEAD without a content length".to_owned()))
    }

    /// Deletes the named objects. B2 only hides them: the bucket needs a
    /// lifecycle rule to free the space (see README.md).
    ///
    /// One request per key: DeleteObjects would mean an XML body that can
    /// report failures inside a `200`, for the sake of a few round trips.
    pub async fn delete_objects(&self, keys: &[String]) -> Result<(), B2Error> {
        if !keys.iter().all(|key| is_valid_key(key)) {
            return Err(B2Error::InvalidKey);
        }
        for batch in keys.chunks(PARALLEL_DELETES) {
            let mut requests = JoinSet::new();
            for key in batch {
                let url = self
                    .bucket
                    .delete_object(Some(&self.credentials), key)
                    .sign(INTERNAL_URL);
                requests.spawn(self.http.delete(url).send());
            }
            while let Some(finished) = requests.join_next().await {
                finished
                    .map_err(|error| B2Error::Rejected(error.to_string()))??
                    .error_for_status()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub fn test_client(endpoint: &str) -> B2 {
    B2::new(endpoint, "us-west-004", "bucket", "key-id", "app-key").unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    #[test]
    fn allows_only_the_listed_extensions() {
        for ok in ["webp", "avif", "jpg", "jpeg", "mp4", "webm"] {
            assert!(content_type_for(ok).is_some(), "{ok}");
        }
        for bad in ["png", "gif", "svg", "html", "js", "mov", "WEBP", ""] {
            assert!(content_type_for(bad).is_none(), "{bad}");
            assert!(new_key("thumbs", "haldi", bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn rejects_traversal_and_malformed_keys() {
        assert!(is_valid_key(&format!("thumbs/haldi/{ID}.webp")));
        assert!(is_valid_key(&format!("display/a-1/{ID}.mp4")));

        for bad in [
            format!("thumbs/../{ID}.webp"),
            format!("thumbs/%2e%2e/{ID}.webp"),
            format!("thumbs/haldi/../{ID}.webp"),
            format!("/thumbs/haldi/{ID}.webp"),
            format!("thumbs\\haldi\\{ID}.webp"),
            format!("other/haldi/{ID}.webp"),
            format!("thumbs/Haldi/{ID}.webp"),
            format!("thumbs/haldi/{ID}.webp.html"),
            format!("thumbs/haldi/{ID}.exe"),
            format!("thumbs/haldi/{}.webp", ID.to_uppercase()),
            "thumbs/haldi/photo.webp".to_owned(),
            "thumbs/haldi/..webp".to_owned(),
        ] {
            assert!(!is_valid_key(&bad), "{bad}");
        }
        for slug in ["", "..", "a/b", "-a", "a-", "a b", &"a".repeat(65)] {
            assert!(!is_valid_slug(slug), "{slug}");
        }
    }

    #[test]
    fn keys_are_random() {
        let first = new_key("thumbs", "haldi", "webp").unwrap();
        let second = new_key("thumbs", "haldi", "webp").unwrap();
        assert_ne!(first, second);
        assert!(first.starts_with("thumbs/haldi/") && first.ends_with(".webp"));
    }

    #[test]
    fn presigned_put_signs_type_length_and_cache_policy() {
        let b2 = test_client("s3.us-west-004.backblazeb2.com");
        let key = format!("display/haldi/{ID}.webp");
        let url = b2
            .presign_put(&key, "image/webp", 1234, UPLOAD_URL_SECS)
            .unwrap();

        assert!(url.starts_with(&format!(
            "https://s3.us-west-004.backblazeb2.com/bucket/{key}?"
        )));
        assert!(url.contains("X-Amz-Expires=600"));
        assert!(
            url.contains(
                "X-Amz-SignedHeaders=cache-control%3Bcontent-length%3Bcontent-type%3Bhost"
            )
        );
        assert!(!url.contains("app-key"));
        assert!(matches!(
            b2.presign_put("../x.webp", "image/webp", 1, 600),
            Err(B2Error::InvalidKey)
        ));
    }
}
