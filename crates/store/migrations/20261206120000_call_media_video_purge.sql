-- Decision 112: with the owner's switch on, the desktop deletes a finalized call's video once the
-- retention has passed, with no Drive copy, and keeps the stems. Three states carry it:
-- `video_purge_due` (marked), `video_purge_kept` (the desktop kept `call.mp4`), `video_purged`
-- (the desktop deleted it). They use the purge's time and reason columns, and need no Drive copy.
ALTER TABLE call_media DROP CONSTRAINT call_media_state_check;
ALTER TABLE call_media DROP CONSTRAINT call_media_marked_while_purging;
ALTER TABLE call_media DROP CONSTRAINT call_media_deleted_when_purged;
ALTER TABLE call_media DROP CONSTRAINT call_media_reason_when_kept;

ALTER TABLE call_media ADD CONSTRAINT call_media_state_check CHECK (state IN
  ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
   'video_purge_due', 'video_purge_kept', 'video_purged', 'finalize_failed', 'erase_due',
   'erased'));
ALTER TABLE call_media ADD CONSTRAINT call_media_marked_while_purging
  CHECK ((state IN ('purge_due', 'purge_kept', 'purged', 'video_purge_due', 'video_purge_kept',
                    'video_purged')) = (purge_marked_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_deleted_when_purged
  CHECK ((state IN ('purged', 'video_purged')) = (purged_at IS NOT NULL));
ALTER TABLE call_media ADD CONSTRAINT call_media_reason_when_kept
  CHECK ((state IN ('purge_kept', 'video_purge_kept')) = (purge_kept_reason IS NOT NULL)
         AND (purge_kept_reason IS NULL) = (purge_kept_at IS NULL));

ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_from_state_check;
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_to_state_check;
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_event_check;
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_from_state_check
  CHECK (from_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'video_purge_due', 'video_purge_kept', 'video_purged', 'finalize_failed', 'erase_due',
     'erased'));
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_to_state_check
  CHECK (to_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'video_purge_due', 'video_purge_kept', 'video_purged', 'finalize_failed', 'erase_due',
     'erased'));
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_event_check
  CHECK (event IN ('finalize_started', 'finalize_succeeded', 'finalize_failed',
    'archive_verified', 'restored', 'purge_due', 'purge_kept', 'local_files_deleted',
    'video_purge_due', 'video_purge_withdrawn', 'erase_requested', 'erased',
    'archive_id_repaired'));
