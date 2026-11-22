-- Where a stored transcript came from (decision 99); the transcript JSON's `source` names the
-- capture app instead. `transcribe_step`: the transcribe step parsed it from the revision's
-- observations, so a rerun rebuilds it. `mc_note`: `lifefs import mc` read it from the
-- `## Transcript` section of the note meeting-capture wrote. No observation backs it, so it is
-- frozen like the other imported mc rows (decision 42).
ALTER TABLE meeting_transcripts
  ADD COLUMN provenance text NOT NULL DEFAULT 'transcribe_step'
    CHECK (provenance IN ('transcribe_step', 'mc_note'));

-- An imported meeting has no `meeting_inputs` row, because no observation set backs its
-- transcript. The input check stays for every transcript the transcribe step made: this column
-- is the revision for those rows and NULL for imported ones, and a foreign key skips a NULL.
ALTER TABLE meeting_transcripts
  ADD COLUMN transcribed_revision bigint
    GENERATED ALWAYS AS (CASE WHEN provenance = 'transcribe_step' THEN input_revision END) STORED;

ALTER TABLE meeting_transcripts
  DROP CONSTRAINT meeting_transcripts_meeting_id_input_revision_fkey;
ALTER TABLE meeting_transcripts
  ADD CONSTRAINT meeting_transcripts_meeting_id_fkey
    FOREIGN KEY (meeting_id) REFERENCES meetings (id);
ALTER TABLE meeting_transcripts
  ADD CONSTRAINT meeting_transcripts_transcribed_input_fkey
    FOREIGN KEY (meeting_id, transcribed_revision)
    REFERENCES meeting_inputs (meeting_id, input_revision);

ALTER TABLE import_records DROP CONSTRAINT import_records_record_kind_check;
ALTER TABLE import_records ADD CONSTRAINT import_records_record_kind_check CHECK (record_kind IN (
  'meet-line', 'huddle-line', 'calendar-match-observation',
  'legacy-meeting', 'calendar-match', 'extraction', 'transcript', 'stt-cache-entry',
  'media-index', 'projection', 'tombstone', 'settings', 'secret'
));
