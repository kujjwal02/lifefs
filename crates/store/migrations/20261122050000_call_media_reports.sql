-- A media_finalize_failed line makes a record in `finalize_failed` with no manifest
-- (decision 88). Every other stored state has its manifest and finalize time.
ALTER TABLE call_media ALTER COLUMN manifest DROP NOT NULL;
ALTER TABLE call_media ALTER COLUMN finalized_at DROP NOT NULL;
ALTER TABLE call_media ADD CONSTRAINT call_media_manifest_unless_failed
  CHECK ((state = 'finalize_failed') = (manifest IS NULL)
         AND (manifest IS NULL) = (finalized_at IS NULL));

-- When the desktop last put the files back, as its media_restored line reports. The retention
-- counts from the later of the capture end and this time, so restored files are not deleted on
-- the next purge pass.
ALTER TABLE call_media ADD COLUMN restored_at timestamptz;

-- Why the desktop's last purge pass kept the files of a marked record (decision 79), and when
-- that pass ran. core's PurgeKept. Cleared when the desktop reports the delete or a restore.
ALTER TABLE call_media ADD COLUMN purge_kept_reason text CHECK (purge_kept_reason IN
  ('too_recent', 'no_archive_folder', 'duplicate_path', 'no_media', 'no_matching_folder',
   'archive_not_verified', 'job_open', 'delete_failed'));
ALTER TABLE call_media ADD COLUMN purge_kept_at timestamptz;
ALTER TABLE call_media ADD CONSTRAINT call_media_purge_kept_whole
  CHECK ((purge_kept_reason IS NULL) = (purge_kept_at IS NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_purge_kept_while_due
  CHECK (purge_kept_reason IS NULL OR (state = 'purged' AND purged_at IS NULL));

-- core reads a manifest file's `relative_path` as a MediaPath and its `sha256` as a Sha256Hex.
-- A stored manifest or media_finalized body that breaks either rule would fail every purge-due
-- poll and every meeting delete, so the migration stops and names it instead.
DO $$
DECLARE
  bad_holder text;
BEGIN
  SELECT holder INTO bad_holder
  FROM (
    SELECT 'call_media row of call ' || cm.call_id::text AS holder, file
    FROM call_media cm, jsonb_array_elements(cm.manifest -> 'files') AS file
    WHERE cm.manifest IS NOT NULL
    UNION ALL
    SELECT 'observation ' || o.id::text, file
    FROM observations o, jsonb_array_elements(o.body -> 'manifest' -> 'files') AS file
    WHERE o.source_id = 'call-audio' AND o.body ->> 'type' = 'media_finalized'
  ) files
  WHERE NOT coalesce((file ->> 'sha256') ~ '^[0-9A-Fa-f]{64}$', false)
     OR NOT coalesce(octet_length(file ->> 'relative_path') BETWEEN 1 AND 1024, false)
     OR (file ->> 'relative_path') ~ '[\\[:cntrl:]]'
     OR ('/' || (file ->> 'relative_path') || '/') ~ '/(\.{1,2})?/'
  LIMIT 1;
  IF FOUND THEN
    RAISE EXCEPTION '% holds a media file whose relative_path or sha256 core cannot read', bad_holder
      USING HINT = 'Fix that file entry by hand, then start the server again.';
  END IF;
END $$;
