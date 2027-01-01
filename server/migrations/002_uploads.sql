-- Uploads that have been signed but not committed. They count against the
-- storage quota, and they tell commit what was actually signed.
--
-- No foreign key on purpose: a reservation must outlive its album until its
-- objects have been removed from B2.
CREATE TABLE IF NOT EXISTS uploads (
    id TEXT PRIMARY KEY,
    album_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    thumb_key TEXT UNIQUE NOT NULL,
    display_key TEXT UNIQUE NOT NULL,
    thumb_bytes INTEGER NOT NULL,
    display_bytes INTEGER NOT NULL,
    aspect_ratio TEXT NOT NULL,
    alt TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);
