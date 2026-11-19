-- A failure on the current revision shows as a failure. A person's retry of a held meeting
-- restarts its chain while the cancelled job waits on an older revision; when that chain fails,
-- the tray must offer the failure, not "Cancelled". Same view as 20261119212000 with the
-- `cancelled` test moved after the failures.
CREATE OR REPLACE VIEW meeting_note_states AS
SELECT
  meetings.id AS meeting_id,
  meetings.input_revision,
  CASE
    WHEN transcript.verdict = 'too_short' THEN 'too_short'
    WHEN latest_write.note_status = 'complete' THEN 'note_ready'
    WHEN jobs_now.active_count > 0 THEN 'writing_note'
    WHEN latest_write.note_status = 'partial' THEN 'summary_failed'
    WHEN jobs_now.failed_count > 0 THEN 'note_failed'
    WHEN jobs_any.cancelled_count > 0 AND jobs_any.active_count = 0 THEN 'cancelled'
    ELSE 'writing_note'
  END AS note_state,
  latest_write.written_at AS note_written_at
FROM meetings
JOIN meeting_inputs AS input
  ON input.meeting_id = meetings.id AND input.input_revision = meetings.input_revision
LEFT JOIN meeting_transcripts AS transcript
  ON transcript.meeting_id = meetings.id AND transcript.input_revision = meetings.input_revision
LEFT JOIN LATERAL (
  SELECT note_status, written_at FROM note_writes
  WHERE note_writes.meeting_id = meetings.id
    AND note_writes.input_revision = meetings.input_revision
  ORDER BY id DESC LIMIT 1
) AS latest_write ON true
CROSS JOIN LATERAL (
  SELECT
    count(*) FILTER (WHERE state IN ('queued', 'leased', 'waiting_retry')) AS active_count,
    count(*) FILTER (WHERE state = 'failed') AS failed_count
  FROM jobs
  WHERE jobs.meeting_id = meetings.id AND jobs.input_revision = meetings.input_revision
) AS jobs_now
CROSS JOIN LATERAL (
  SELECT
    count(*) FILTER (WHERE state IN ('queued', 'leased', 'waiting_retry')) AS active_count,
    count(*) FILTER (WHERE state = 'cancelled') AS cancelled_count
  FROM jobs
  WHERE jobs.meeting_id = meetings.id
) AS jobs_any;
