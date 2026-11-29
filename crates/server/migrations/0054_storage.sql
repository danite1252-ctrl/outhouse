-- Storage (storage.rs): sizes for avatars and banners, emoji and stickers
-- (attachments, sounds and drafts already had them), so Server status can add
-- up what's stored from the database instead of walking the upload folder.
-- Rows from before this are filled in from the files on disk by the server.
ALTER TABLE profile_files ADD COLUMN size BIGINT;
ALTER TABLE emojis ADD COLUMN size BIGINT;
ALTER TABLE stickers ADD COLUMN size BIGINT;

-- The disk-space alert level last told to the site owner: ok, warn, crit or
-- stop (uploads paused). One alert per crossing; it survives restarts.
ALTER TABLE site_settings ADD COLUMN storage_alert_level TEXT NOT NULL DEFAULT 'ok';
