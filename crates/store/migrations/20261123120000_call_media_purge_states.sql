-- The purge's steps become core CallMedia states, so no reader works out a state from null
-- columns: `purge_due` (marked; the desktop may delete), `purge_kept` (the desktop kept the
-- files), `purged` (the desktop deleted them). Decision 93 adds the erase of a purged meeting's
-- media: `erase_due` and `erased`. Each time column belongs to the states named in its CHECK.
-- Until now `purged` meant marked, with `purged_at` and the keep reason telling the rest.
ALTER TABLE call_media DROP CONSTRAINT call_media_state_check;
ALTER TABLE call_media DROP CONSTRAINT call_media_check;
ALTER TABLE call_media DROP CONSTRAINT call_media_check1;
ALTER TABLE call_media DROP CONSTRAINT call_media_check2;
ALTER TABLE call_media DROP CONSTRAINT call_media_purge_kept_reason_check;
ALTER TABLE call_media DROP CONSTRAINT call_media_purge_kept_while_due;
ALTER TABLE call_media DROP CONSTRAINT call_media_purge_kept_whole;
ALTER TABLE call_media DROP CONSTRAINT call_media_manifest_unless_failed;

UPDATE call_media SET state = 'purge_kept'
WHERE state = 'purged' AND purged_at IS NULL AND purge_kept_reason IS NOT NULL;
UPDATE call_media SET state = 'purge_due'
WHERE state = 'purged' AND purged_at IS NULL AND purge_kept_reason IS NULL;

-- When the meeting purge asked for the erase, and when the desktop reported it done.
ALTER TABLE call_media ADD COLUMN erase_requested_at timestamptz;
ALTER TABLE call_media ADD COLUMN erased_at timestamptz;

ALTER TABLE call_media ADD CONSTRAINT call_media_state_check CHECK (state IN
  ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
   'finalize_failed', 'erase_due', 'erased'));
-- No record is due for purge or purged without a verified archive.
ALTER TABLE call_media ADD CONSTRAINT call_media_archived_with_drive_copy
  CHECK (state NOT IN ('archived', 'purge_due', 'purge_kept', 'purged')
         OR (drive_folder_id IS NOT NULL AND archived_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_marked_while_purging
  CHECK ((state IN ('purge_due', 'purge_kept', 'purged')) = (purge_marked_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_deleted_when_purged
  CHECK ((state = 'purged') = (purged_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_purge_kept_reason_check
  CHECK (purge_kept_reason IN
    ('too_recent', 'no_archive_folder', 'duplicate_path', 'no_media', 'no_matching_folder',
     'archive_not_verified', 'job_open', 'delete_failed', 'archive_off', 'drive_needs_consent',
     'other_drive_folder', 'local_fault'));
ALTER TABLE call_media ADD CONSTRAINT call_media_reason_when_kept
  CHECK ((state = 'purge_kept') = (purge_kept_reason IS NOT NULL)
         AND (purge_kept_reason IS NULL) = (purge_kept_at IS NULL));
-- A failed finalize wrote no manifest, and an erase can follow it.
ALTER TABLE call_media ADD CONSTRAINT call_media_manifest_unless_failed
  CHECK ((manifest IS NULL) = (finalized_at IS NULL)
         AND (state <> 'finalize_failed' OR manifest IS NULL)
         AND (state IN ('finalize_failed', 'erase_due', 'erased') OR manifest IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_erase_asked_while_erasing
  CHECK ((state IN ('erase_due', 'erased')) = (erase_requested_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_erased_when_erased
  CHECK ((state = 'erased') = (erased_at IS NOT NULL));

ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_from_state_check;
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_to_state_check;
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_event_check;
-- A `purge_due` row marked a record; it did not delete files.
UPDATE call_media_transitions SET to_state = 'purge_due' WHERE event = 'purge_due';
-- The keep and delete reports had no rows; the current ones get one at their report time.
INSERT INTO call_media_transitions (call_id, at, from_state, to_state, event)
SELECT call_id, purge_kept_at, 'purge_due', 'purge_kept', 'purge_kept'
FROM call_media WHERE state = 'purge_kept';
INSERT INTO call_media_transitions (call_id, at, from_state, to_state, event)
SELECT call_id, purged_at, 'purge_due', 'purged', 'local_files_deleted'
FROM call_media WHERE state = 'purged';
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_from_state_check
  CHECK (from_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'finalize_failed', 'erase_due', 'erased'));
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_to_state_check
  CHECK (to_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'finalize_failed', 'erase_due', 'erased'));
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_event_check
  CHECK (event IN ('finalize_started', 'finalize_succeeded', 'finalize_failed',
    'archive_verified', 'restored', 'purge_due', 'purge_kept', 'local_files_deleted',
    'erase_requested', 'erased', 'archive_id_repaired'));

-- The replay applies stored `media_erased` lines too, so a rebuilt record of an erased meeting
-- ends `erased`. The index predicate matches the replay query's literal filter.
DROP INDEX observations_replayed_media_lines;
CREATE INDEX observations_replayed_media_lines ON observations (external_id)
  WHERE source_id = 'call-audio'
    AND body ->> 'type' IN
      ('media_finalize_failed', 'media_finalized', 'media_archived', 'media_restored',
       'media_erased');
