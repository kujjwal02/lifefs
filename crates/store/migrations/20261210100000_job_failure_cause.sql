-- A failed job says why in its own data: `edits_refused` when the owner's edits refused the note
-- write (decision 141), `fault` for any other failure. The worker sets it in the statement that
-- fails the job, from the typed step outcome. Readers never parse `last_error`.
ALTER TABLE jobs ADD COLUMN failure_cause text
  CHECK (failure_cause IN ('fault', 'edits_refused'));

-- A render whose newest note write for the meeting is a refusal failed because of the edits.
-- Imported and older rows have no other record of the cause.
UPDATE jobs SET failure_cause = 'edits_refused'
WHERE state = 'failed' AND kind = 'render_note'
  AND (SELECT note_writes.outcome FROM note_writes
       WHERE note_writes.meeting_id = jobs.meeting_id
       ORDER BY note_writes.id DESC LIMIT 1) = 'refused_for_edits';
UPDATE jobs SET failure_cause = 'fault' WHERE state = 'failed' AND failure_cause IS NULL;

ALTER TABLE jobs ADD CONSTRAINT jobs_failure_cause_matches_state
  CHECK ((state = 'failed') = (failure_cause IS NOT NULL));
