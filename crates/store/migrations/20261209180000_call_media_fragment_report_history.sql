-- Decision 128: every fragment release report the desktop sends, one row each. A record shows its
-- newest report by `reported_at`. `release` is the pass's outcome: `kept` (a later pass tries
-- again), `gave_up` (no pass tries again) or `released`. A kept or given-up release carries its
-- reason. `reported_at` is the pass's time by the Mac's clock; `received_at` is the server's.
CREATE TABLE call_media_fragment_reports (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  call_id uuid NOT NULL REFERENCES call_media (call_id) ON DELETE CASCADE,
  release text NOT NULL CHECK (release IN ('kept', 'gave_up', 'released')),
  kept_reason text
    CHECK (kept_reason IN
      ('not_finalized', 'call_file_not_regular', 'call_file_changed', 'no_video_in_call_file',
       'call_file_short', 'fragments_in_manifest', 'unsafe_path', 'delete_failed',
       'local_fault')),
  reported_at timestamptz NOT NULL,
  received_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT call_media_fragment_reports_kept_with_reason
    CHECK ((release IN ('kept', 'gave_up')) = (kept_reason IS NOT NULL)),
  -- An outbox resend carries the pass's own time, so it adds no second row.
  CONSTRAINT call_media_fragment_reports_once UNIQUE (call_id, reported_at)
);

-- The single report the columns held is the first history row of its call.
INSERT INTO call_media_fragment_reports (call_id, release, kept_reason, reported_at)
SELECT call_id, fragments_release, fragments_kept_reason, fragments_reported_at
FROM call_media
WHERE fragments_release IS NOT NULL;

DROP INDEX call_media_fragments_kept;
ALTER TABLE call_media
  DROP CONSTRAINT call_media_fragments_reported_together,
  DROP CONSTRAINT call_media_fragments_kept_with_reason,
  DROP COLUMN fragments_release,
  DROP COLUMN fragments_kept_reason,
  DROP COLUMN fragments_reported_at;
