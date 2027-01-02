//! The public gallery: every public album, grouped by category.

use axum::{
    Json, Router,
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    routing::get,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    AppState,
    media::{ITEM_COLUMNS, Item},
    routes::admin_media::{ApiError, ApiResult, with_db},
};

const CACHE: &str = "public, max-age=60, s-maxage=300, stale-while-revalidate=86400";
const DEFAULT_LIMIT: u32 = 60;
const MAX_LIMIT: u32 = 200;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/portfolio", get(portfolio))
}

#[derive(Deserialize)]
struct Page {
    category: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
}

#[derive(Serialize)]
struct Category {
    id: String,
    name: String,
    slug: String,
}

#[derive(Serialize)]
struct Portfolio {
    categories: Vec<Category>,
    images: Map<String, Value>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    portfolio: Portfolio,
    next_cursor: Option<String>,
}

fn category_name(slug: &str) -> String {
    match slug {
        "all" => return "All Work".to_owned(),
        "pre-wedding-photos-and-videos" => return "Pre-Wedding".to_owned(),
        _ => {}
    }
    slug.split(['-', '_', ' '])
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// With no parameters, everything. Any parameter turns on paging.
async fn portfolio(
    State(state): State<AppState>,
    Query(page): Query<Page>,
) -> ApiResult<impl IntoResponse> {
    let paged = page.category.is_some() || page.cursor.is_some() || page.limit.is_some();
    let limit = if paged {
        page.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize
    } else {
        usize::MAX - 1
    };
    let cdn = state.media_cdn.clone();

    let (categories, mut rows) = with_db(&state, move |conn| {
        let categories = conn
            .prepare(
                "SELECT DISTINCT a.category FROM albums a JOIN media m ON m.album_id = a.id
                 WHERE a.visibility = 'public' ORDER BY a.category",
            )?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        // Numbered so the cursor can be any item, whatever the sort keys.
        let sql = format!(
            "WITH ordered AS (
                 SELECT {ITEM_COLUMNS}, a.category, ROW_NUMBER() OVER (
                     ORDER BY a.sort_order, a.created_at DESC, a.id,
                              m.sort_order, m.created_at DESC, m.id) AS position
                 FROM media m JOIN albums a ON a.id = m.album_id
                 WHERE a.visibility = 'public' AND (?1 IS NULL OR a.category = ?1))
             SELECT * FROM ordered
             WHERE ?2 IS NULL OR position > (SELECT position FROM ordered WHERE id = ?2)
             ORDER BY position LIMIT ?3"
        );
        let rows = conn
            .prepare(&sql)?
            .query_map(
                params![
                    page.category,
                    page.cursor,
                    // One extra row tells whether there is a next page.
                    i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX)
                ],
                |row| Ok((row.get::<_, String>(8)?, Item::from_row(row, &cdn)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((categories, rows))
    })
    .await?;

    let next_cursor = (rows.len() > limit).then(|| {
        rows.truncate(limit);
        rows.last().map(|(_, item)| item.id.clone())
    });

    let mut images = Map::new();
    for (category, item) in rows {
        let value = serde_json::to_value(item).map_err(ApiError::internal)?;
        if let Value::Array(items) = images
            .entry(category)
            .or_insert_with(|| Value::Array(vec![]))
        {
            items.push(value);
        }
    }
    let categories = std::iter::once("all".to_owned())
        .chain(categories)
        .map(|slug| Category {
            id: slug.clone(),
            name: category_name(&slug),
            slug,
        })
        .collect();

    Ok((
        [(header::CACHE_CONTROL, CACHE)],
        Json(Response {
            portfolio: Portfolio { categories, images },
            next_cursor: next_cursor.flatten(),
        }),
    ))
}
