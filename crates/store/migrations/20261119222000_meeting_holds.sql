-- Cancel is per meeting (decision 53). A meeting is held while a cancelled job sits on the
-- newest revision any of its jobs reached: a person cancelled the chain there and nobody has
-- retried it. A retry moves that job, or restarts the chain on a newer revision, which ends
-- the hold with no extra state. The chain's submit and retry and the tray's note state read
-- this one view. `job_id` is the job a retry acts on.
CREATE VIEW meeting_holds AS
SELECT DISTINCT ON (jobs.meeting_id)
  jobs.meeting_id,
  jobs.id AS job_id,
  jobs.input_revision
FROM jobs
WHERE jobs.state = 'cancelled'
  AND jobs.input_revision = (
    SELECT max(newest.input_revision) FROM jobs AS newest
    WHERE newest.meeting_id = jobs.meeting_id
  )
ORDER BY jobs.meeting_id, jobs.updated_at DESC, jobs.id DESC;

-- The tray's note state reads the hold from the view. Same view as 20261119221000 otherwise.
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
LEFT JOIN meeting_holds AS hold ON hold.meeting_id = meetings.id;
