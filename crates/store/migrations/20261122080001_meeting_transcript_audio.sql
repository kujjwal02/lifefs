-- The call audio observations the transcript of one input revision merged. The revision's
-- input lists the Meet or huddle observations only; the audio lines join the call by the
-- ownership rule when the transcribe step runs, so this row records which ones it read. No step
-- reads it: it is for audit and debugging.
CREATE TABLE meeting_transcript_audio (
  meeting_id uuid NOT NULL,
  input_revision bigint NOT NULL,
  -- Sorted and without repeats. Empty when the call had no audio line.
  observation_ids uuid[] NOT NULL,
  recorded_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, input_revision),
  FOREIGN KEY (meeting_id, input_revision)
    REFERENCES meeting_inputs (meeting_id, input_revision) ON DELETE CASCADE
);
