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
