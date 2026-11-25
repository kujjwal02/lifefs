-- Whether an imported file's Drive id follows the rule of call_media's drive_folder_id
-- (`drive_id`), so the server can stream the copy and the library read can parse it strictly,
-- or not (`unreadable`). mc wrote these ids, and a row with an unreadable one keeps every column
-- as mc wrote it: the reader shows its Drive copy as one it cannot open. NULL when the file has
-- no Drive copy. A new row must say `drive_id`; the import parses each id with DriveFileId.
ALTER TABLE media_files ADD COLUMN drive_file_id_form text
  CHECK (drive_file_id_form IN ('drive_id', 'unreadable'));

UPDATE media_files
SET drive_file_id_form = CASE
  WHEN drive_file_id ~ '^[A-Za-z0-9_-]+$' THEN 'drive_id'
  ELSE 'unreadable'
END
WHERE drive_file_id IS NOT NULL;

ALTER TABLE media_files ADD CONSTRAINT media_files_drive_file_id_form_set
  CHECK ((drive_file_id_form IS NULL) = (drive_file_id IS NULL));

-- The same rule as the store's intake check and DriveFileId::parse.
ALTER TABLE media_files ADD CONSTRAINT media_files_drive_file_id_is_drive_id
  CHECK (drive_file_id_form IS DISTINCT FROM 'drive_id' OR drive_file_id ~ '^[A-Za-z0-9_-]+$');
