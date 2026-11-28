-- `unsafe_fragment_path`: a purge found a symlink or a folder in a video segment folder and
-- deleted nothing.
-- Decision 112: switching the video purge off moves a marked record to `video_purge_withdrawn`,
-- not `finalized`, so the late delete of a pass that held the mark is a move of the lifecycle
-- and not a read of the history. The state keeps `purge_marked_at`, the mark that delete acted on.
-- A record a withdrawal left `finalized` before this migration takes the new state when its last
-- move was that withdrawal, and gets its mark time back from the history.
ALTER TABLE call_media DROP CONSTRAINT call_media_state_check;
ALTER TABLE call_media DROP CONSTRAINT call_media_marked_while_purging;

UPDATE call_media cm
SET state = 'video_purge_withdrawn',
    purge_marked_at = (SELECT max(t.at) FROM call_media_transitions t
                       WHERE t.call_id = cm.call_id AND t.event = 'video_purge_due')
WHERE cm.state = 'finalized'
  AND (SELECT t.event FROM call_media_transitions t WHERE t.call_id = cm.call_id
       ORDER BY t.at DESC, t.id DESC LIMIT 1) = 'video_purge_withdrawn';

ALTER TABLE call_media ADD CONSTRAINT call_media_state_check CHECK (state IN
  ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
   'video_purge_due', 'video_purge_kept', 'video_purged', 'video_purge_withdrawn',
   'finalize_failed', 'erase_due', 'erased'));
ALTER TABLE call_media ADD CONSTRAINT call_media_marked_while_purging
  CHECK ((state IN ('purge_due', 'purge_kept', 'purged', 'video_purge_due', 'video_purge_kept',
                    'video_purged', 'video_purge_withdrawn')) = (purge_marked_at IS NOT NULL));

ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_from_state_check;
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_to_state_check;
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_from_state_check
  CHECK (from_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'video_purge_due', 'video_purge_kept', 'video_purged', 'video_purge_withdrawn',
     'finalize_failed', 'erase_due', 'erased'));
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_to_state_check
  CHECK (to_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purge_due', 'purge_kept', 'purged',
     'video_purge_due', 'video_purge_kept', 'video_purged', 'video_purge_withdrawn',
     'finalize_failed', 'erase_due', 'erased'));

ALTER TABLE call_media DROP CONSTRAINT call_media_purge_kept_reason_check;
ALTER TABLE call_media ADD CONSTRAINT call_media_purge_kept_reason_check
  CHECK (purge_kept_reason IN
    ('too_recent', 'no_archive_folder', 'duplicate_path', 'no_media', 'no_matching_folder',
     'archive_not_verified', 'job_open', 'delete_failed', 'archive_off', 'drive_needs_consent',
     'other_drive_folder', 'local_fault', 'unsafe_fragment_path'));
