-- Decision 128: the desktop's last report on a call's video fragments. `fragments_release` is the
-- fragment release pass's outcome: `kept` (a later pass tries again), `gave_up` (no pass tries
-- again) or `released`. A kept or given-up release carries its reason. `fragments_reported_at`
-- is the pass's time by the Mac's clock; the store keeps the newest report.
ALTER TABLE call_media
  ADD COLUMN fragments_release text
    CHECK (fragments_release IN ('kept', 'gave_up', 'released')),
  ADD COLUMN fragments_kept_reason text
    CHECK (fragments_kept_reason IN
      ('not_finalized', 'call_file_not_regular', 'call_file_changed', 'no_video_in_call_file',
       'call_file_short', 'fragments_in_manifest', 'unsafe_path', 'delete_failed',
       'local_fault')),
  ADD COLUMN fragments_reported_at timestamptz,
  ADD CONSTRAINT call_media_fragments_reported_together
    CHECK ((fragments_release IS NULL) = (fragments_reported_at IS NULL)),
  ADD CONSTRAINT call_media_fragments_kept_with_reason
    CHECK (COALESCE(fragments_release IN ('kept', 'gave_up'), false)
           = (fragments_kept_reason IS NOT NULL));

-- The Settings list of kept calls reads the kept releases only.
CREATE INDEX call_media_fragments_kept ON call_media (media_at)
  WHERE fragments_release IN ('kept', 'gave_up');
