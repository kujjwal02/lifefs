-- An imported file's Drive id follows the same rule as call_media's drive_folder_id, so the
-- library read can parse it strictly. A file that is also on this Mac keeps its Mac copy and
-- drops the Drive copy whose id is no Drive id. A Drive-only file with such an id is left, and
-- the CHECK below then stops the migration: only a new meeting-capture import can rebuild it.
UPDATE media_files
SET placement = 'local', drive_account = NULL, drive_file_id = NULL, drive_name = NULL,
  drive_size_bytes = NULL, drive_md5 = NULL, drive_web_view_link = NULL
WHERE placement = 'local_and_drive' AND drive_file_id !~ '^[A-Za-z0-9_-]+$';

-- The same rule as the store's intake check and DriveFileId::parse.
ALTER TABLE media_files ADD CONSTRAINT media_files_drive_file_id_is_drive_id
  CHECK (drive_file_id ~ '^[A-Za-z0-9_-]+$');
