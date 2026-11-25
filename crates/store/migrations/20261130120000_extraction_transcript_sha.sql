-- The SHA-256 of the transcript an extraction run read. A rerun on the same input revision
-- replaces that revision's transcript in place (decision 99), so the revision alone does not say
-- which transcript a run read. NULL on a row recorded before this column whose transcript cannot
-- be told: such a row never counts as made from the current transcript.
ALTER TABLE extractions
  ADD COLUMN transcript_sha256 bytea CHECK (octet_length(transcript_sha256) = 32);

-- A run recorded after its revision's transcript was last written read that transcript. A run
-- recorded before it read a transcript the rerun has since replaced, so it stays NULL.
UPDATE extractions
SET transcript_sha256 = transcript.transcript_sha256
FROM meeting_transcripts AS transcript
WHERE transcript.meeting_id = extractions.meeting_id
  AND transcript.input_revision = extractions.input_revision
  AND extractions.recorded_at > transcript.made_at;

CREATE INDEX extractions_complete_transcript
  ON extractions (meeting_id, transcript_sha256, id DESC)
  WHERE status = 'complete';

-- Meetings whose newest complete run has no hash: no run counts as made from their current
-- transcript, so reuse never takes it. The pipeline sweep drains this table into extract jobs,
-- one per meeting, through the job chain. Until that run lands, a render keeps the old run's
-- notes (`unhashed_complete_extraction`), so no note loses its summary.
CREATE TABLE extraction_reruns_due (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  recorded_at timestamptz NOT NULL DEFAULT now()
);

INSERT INTO extraction_reruns_due (meeting_id)
SELECT newest.meeting_id
FROM (
  SELECT DISTINCT ON (meeting_id) meeting_id, transcript_sha256
  FROM extractions
  WHERE status = 'complete'
  ORDER BY meeting_id, id DESC
) AS newest
WHERE newest.transcript_sha256 IS NULL;
