-- The echo pass's validated decisions for one merged transcript. A transcribe rerun over the same
-- merge reuses them instead of asking the model again, and the row says which mic lines were
-- muted and why. Numbers only: no transcript text.
CREATE TABLE echo_judgements (
  meeting_id uuid NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
  -- SHA-256 of the merged transcript JSON before the echo pass.
  merged_transcript_sha256 bytea NOT NULL CHECK (octet_length(merged_transcript_sha256) = 32),
  -- SHA-256 of what judges: the echo prompt, its examples and the code that builds the request
  -- and validates the reply. A change to any of them judges each merge again.
  judge_sha256 bytea NOT NULL CHECK (octet_length(judge_sha256) = 32),
  runner text NOT NULL CHECK (runner <> ''),
  model text NOT NULL CHECK (model <> ''),
  -- Each muted mic line: `mic_seq`, the remote lines it repeats as `system_seqs`, and its span
  -- as `start` and `end` in ms. The seqs index the merged transcript's segments.
  muted_spans jsonb NOT NULL CHECK (jsonb_typeof(muted_spans) = 'array'),
  judged_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, merged_transcript_sha256, judge_sha256)
);
