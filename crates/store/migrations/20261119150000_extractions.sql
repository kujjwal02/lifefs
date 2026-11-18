-- Meeting notes the extraction pipeline derived from a meeting's transcript. Append-only: a
-- reprocess adds a row and readers take the newest. The prompt version says which prompt,
-- envelope and reply schema made the row.
CREATE TABLE extractions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  prompt_version text NOT NULL CHECK (prompt_version <> ''),
  runner text NOT NULL CHECK (runner IN ('claude-code')),
  model text NOT NULL CHECK (model <> ''),
  repair_turns smallint NOT NULL CHECK (repair_turns BETWEEN 0 AND 2),
  status text NOT NULL CHECK (status IN ('complete', 'partial', 'empty')),
  -- The checked notes with every quote's verdict. Set only when complete.
  extraction jsonb,
  -- Why no notes came, such as `truncated` or `sign_in`. Set only when partial.
  failure_code text CHECK (failure_code <> ''),
  recorded_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((status = 'complete') = (extraction IS NOT NULL)),
  CHECK ((status = 'partial') = (failure_code IS NOT NULL))
);

CREATE INDEX extractions_meeting ON extractions (meeting_id, id DESC);
