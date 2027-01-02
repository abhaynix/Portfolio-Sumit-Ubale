-- What has been imported from Google Drive. A row outlives its media on
-- purpose: a photo deleted in the admin panel must not be imported again.
CREATE TABLE IF NOT EXISTS drive_files (
    drive_file_id TEXT PRIMARY KEY,
    size INTEGER NOT NULL,
    mod_time TEXT NOT NULL,
    media_id TEXT NOT NULL,
    album_id TEXT NOT NULL
);
