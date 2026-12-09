-- A render the owner's edits refused leaves a `note_writes` row with outcome `refused_for_edits`
-- and 0 bytes, so the tray can offer "Overwrite my edits" for that note only (decision 141).
ALTER TABLE note_writes DROP CONSTRAINT note_writes_outcome_check;
ALTER TABLE note_writes ADD CONSTRAINT note_writes_outcome_check
  CHECK (outcome IN ('created', 'updated', 'unchanged', 'refused_for_edits'));
ALTER TABLE note_writes DROP CONSTRAINT note_writes_check;
ALTER TABLE note_writes ADD CONSTRAINT note_writes_check
  CHECK ((outcome IN ('unchanged', 'refused_for_edits')) = (bytes_written = 0));

-- `edits_block_note`: the newest render on the current revision was refused for the owner's
-- edits and nothing runs now. A retry shows `writing_note`, and a later write on the revision
-- ends it. The note on disk is read from the newest row that wrote, so a refusal never hides it.
-- Same view as 20261119222000 otherwise.
CREATE OR REPLACE VIEW meeting_note_states AS
SELECT
  meetings.id AS meeting_id,
  meetings.input_revision,
  CASE
    WHEN transcript.verdict = 'too_short' THEN 'too_short'
    WHEN latest_render.outcome = 'refused_for_edits' AND jobs_now.active_count = 0
      THEN 'edits_block_note'
    WHEN latest_write.note_status = 'complete' THEN 'note_ready'
    WHEN jobs_now.active_count > 0 THEN 'writing_note'
    WHEN latest_write.note_status = 'partial' THEN 'summary_failed'
    WHEN jobs_now.failed_count > 0 THEN 'note_failed'
    WHEN hold.job_id IS NOT NULL THEN 'cancelled'
    ELSE 'writing_note'
  END AS note_state,
  latest_write.written_at AS note_written_at
FROM meetings
JOIN meeting_inputs AS input
  ON input.meeting_id = meetings.id AND input.input_revision = meetings.input_revision
LEFT JOIN meeting_transcripts AS transcript
  ON transcript.meeting_id = meetings.id AND transcript.input_revision = meetings.input_revision
LEFT JOIN LATERAL (
  SELECT outcome FROM note_writes
  WHERE note_writes.meeting_id = meetings.id
    AND note_writes.input_revision = meetings.input_revision
  ORDER BY id DESC LIMIT 1
) AS latest_render ON true
LEFT JOIN LATERAL (
  SELECT note_status, written_at FROM note_writes
  WHERE note_writes.meeting_id = meetings.id
    AND note_writes.input_revision = meetings.input_revision
    AND note_writes.outcome <> 'refused_for_edits'
  ORDER BY id DESC LIMIT 1
) AS latest_write ON true
CROSS JOIN LATERAL (
  SELECT
    count(*) FILTER (WHERE state IN ('queued', 'leased', 'waiting_retry')) AS active_count,
    count(*) FILTER (WHERE state = 'failed') AS failed_count
  FROM jobs
  WHERE jobs.meeting_id = meetings.id AND jobs.input_revision = meetings.input_revision
) AS jobs_now
LEFT JOIN meeting_holds AS hold ON hold.meeting_id = meetings.id;
