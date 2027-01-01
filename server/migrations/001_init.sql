-- Every statement is idempotent: this file runs on each startup.

CREATE TABLE IF NOT EXISTS albums (
    id TEXT PRIMARY KEY,
    slug TEXT UNIQUE NOT NULL,
    title TEXT NOT NULL,
    category TEXT NOT NULL,
    visibility TEXT NOT NULL DEFAULT 'public',
    pin_hash TEXT,
    drive_download_url TEXT,
    expires_at INTEGER,
    sort_order INTEGER DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS media (
    id TEXT PRIMARY KEY,
    album_id TEXT NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    thumb_key TEXT NOT NULL,
    display_key TEXT NOT NULL,
    bytes_stored INTEGER NOT NULL DEFAULT 0,
    aspect_ratio TEXT NOT NULL,
    alt TEXT NOT NULL,
    video_embed_url TEXT,
    drive_file_id TEXT,
    sort_order INTEGER DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    job_type TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_media_album_order ON media(album_id, sort_order, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_media_drive_id ON media(drive_file_id);
