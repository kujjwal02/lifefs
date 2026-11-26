-- The caption check is its own job kind (decision 122): the model reads a sample of a call's
-- captions beside the chain, and the echo pass of the same revision starts after its verdict.
ALTER TABLE jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE jobs ADD CONSTRAINT jobs_kind_check
  CHECK (kind IN ('transcribe', 'match_calendar', 'extract', 'render_note', 'echo_pass',
                  'caption_check'));

-- The caption check's verdict on one sample of a meeting's captions. The transcribe step reads
-- it for every revision with the same sample, so a rerun asks the model nothing. No caption
-- text: the key is a hash of the prompt and the sample. The runner, model, revision, pipeline
-- version and time are for audit.
CREATE TABLE caption_verdicts (
  meeting_id uuid NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
  -- SHA-256 of the prompt and the sampled caption lines as the model reads them.
  question_sha256 bytea NOT NULL CHECK (octet_length(question_sha256) = 32),
  runner text NOT NULL CHECK (runner <> ''),
  model text NOT NULL CHECK (model <> ''),
  verdict text NOT NULL CHECK (verdict IN ('coherent', 'garbled', 'other_language')),
  -- The revision whose captions were sampled.
  input_revision bigint NOT NULL CHECK (input_revision > 0),
  pipeline_version text NOT NULL CHECK (pipeline_version <> ''),
  judged_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, question_sha256)
);

-- When the owner marked the meeting's call for speech-to-text in every window (decision 121).
-- An owner fact, kept apart from the derived meeting columns so a rebuild of them keeps it, as
-- `meeting_title_edits` does. A row means marked; the first mark's time stays. The meeting
-- purge deletes it with the meeting.
CREATE TABLE meeting_speech_marks (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  marked_at timestamptz NOT NULL DEFAULT now()
);
