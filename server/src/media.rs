//! How stored media is described to browsers.

use rusqlite::Row;
use serde::Serialize;

pub const DEFAULT_CDN_URL: &str = "https://media.supf.in";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    /// Same as `display_src`; the name the gallery has always used.
    pub src: String,
    pub thumb_src: String,
    pub display_src: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embed_url: Option<String>,
    pub alt: String,
    pub aspect_ratio: String,
}

/// The columns `Item::from_row` reads, from `media m JOIN albums a`.
pub const ITEM_COLUMNS: &str = "m.id, a.title, m.kind, m.thumb_key, m.display_key,
    m.video_embed_url, m.alt, m.aspect_ratio";

/// An embed has no stored objects, so its keys are empty.
pub fn url(cdn: &str, key: &str) -> String {
    if key.is_empty() {
        String::new()
    } else {
        format!("{cdn}/{key}")
    }
}

impl Item {
    pub fn from_row(row: &Row<'_>, cdn: &str) -> rusqlite::Result<Self> {
        let thumb_src = url(cdn, &row.get::<_, String>(3)?);
        let display_src = url(cdn, &row.get::<_, String>(4)?);
        let embed_url: Option<String> = row.get(5)?;
        Ok(Self {
            id: row.get(0)?,
            title: row.get(1)?,
            kind: row.get(2)?,
            src: embed_url.clone().unwrap_or_else(|| display_src.clone()),
            thumb_src,
            display_src,
            embed_url,
            alt: row.get(6)?,
            aspect_ratio: row.get(7)?,
        })
    }
}
