-- The meeting pipeline: what each run reads, what each step derives, and the note it writes.

-- The input a meeting's jobs work on: a set of observation ids per revision. Append-only. A new
-- set gets the next revision, and the jobs on an older one are superseded.
CREATE TABLE meeting_inputs (
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  -- Sorted and without repeats, so two submissions of one set compare equal.
  observation_ids uuid[] NOT NULL CHECK (cardinality(observation_ids) >= 1),
  recorded_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, input_revision)
);

-- Derived: the transcript parsed from one input revision. A rerun replaces it, so the newest
-- parser's output stands; the observations rebuild it at any time.
CREATE TABLE meeting_transcripts (
  meeting_id uuid NOT NULL,
  input_revision bigint NOT NULL,
  pipeline_version text NOT NULL CHECK (pipeline_version <> ''),
  -- `too_short`: under 3 segments, or a huddle under 120 s. No note follows.
  verdict text NOT NULL CHECK (verdict IN ('kept', 'too_short')),
  segment_count integer NOT NULL CHECK (segment_count >= 0),
  duration_ms bigint NOT NULL,
  -- SHA-256 of the transcript JSON. An extraction is reused for an equal transcript.
  transcript_sha256 bytea NOT NULL CHECK (octet_length(transcript_sha256) = 32),
  transcript jsonb NOT NULL,
  made_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, input_revision),
  FOREIGN KEY (meeting_id, input_revision) REFERENCES meeting_inputs (meeting_id, input_revision)
);

-- Derived: the calendar event behind one input revision, by the pure match over stored events.
CREATE TABLE meeting_calendar_matches (
  meeting_id uuid NOT NULL,
  input_revision bigint NOT NULL,
  verdict text NOT NULL CHECK (verdict IN ('matched', 'unmatched')),
  -- Why no event matched. Set only when unmatched.
  no_match_reason text CHECK (no_match_reason IN ('huddle', 'no_account', 'no_overlapping_event')),
  -- The observation of the matched event version. Set only when matched.
  event_observation_id uuid REFERENCES observations (id),
  event_title text,
  -- Invitee names, rooms left out. An empty array when unmatched.
  invited_names jsonb NOT NULL DEFAULT '[]',
  made_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, input_revision),
  FOREIGN KEY (meeting_id, input_revision) REFERENCES meeting_inputs (meeting_id, input_revision),
  CHECK ((verdict = 'unmatched') = (no_match_reason IS NOT NULL)),
  CHECK ((verdict = 'matched') = (event_observation_id IS NOT NULL)),
  CHECK (verdict = 'matched' OR event_title IS NULL)
);

-- The note lifefs owns for a meeting it captured: where it is and the hashes that tell lifefs's
-- own writes from the user's edits. The path is absolute, so a new notes folder leaves old notes
-- where they are. mc-imported notes stay in `projections`.
CREATE TABLE note_projections (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  note_path text NOT NULL UNIQUE CHECK (note_path LIKE '/%'),
  -- Hex SHA-256 of every whole note lifefs wrote or started to write.
  known_note_sha256s text[] NOT NULL DEFAULT '{}',
  -- Section name to the hex SHA-256 of its text as lifefs last wrote it.
  section_sha256s jsonb NOT NULL DEFAULT '{}',
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- Append-only: one row per finished render, for the tray's note state and `lifefs reprocess`.
CREATE TABLE note_writes (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  -- `partial`: the note holds the transcript only (decision 18).
  note_status text NOT NULL CHECK (note_status IN ('complete', 'partial')),
  outcome text NOT NULL CHECK (outcome IN ('created', 'updated', 'unchanged')),
  bytes_written bigint NOT NULL CHECK (bytes_written >= 0),
  pipeline_version text NOT NULL CHECK (pipeline_version <> ''),
  written_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((outcome = 'unchanged') = (bytes_written = 0))
);

CREATE INDEX note_writes_meeting ON note_writes (meeting_id, id DESC);

-- The tray's note state per captured meeting, on its current input revision. Intake's recent
-- calls route joins it on `meeting_id`. Meetings with no submitted input are absent.
CREATE VIEW meeting_note_states AS
SELECT
  meetings.id AS meeting_id,
  meetings.input_revision,
  CASE
    WHEN transcript.verdict = 'too_short' THEN 'too_short'
    WHEN latest_write.note_status = 'complete' THEN 'note_ready'
    WHEN jobs_now.active_count > 0 THEN 'writing_note'
    WHEN latest_write.note_status = 'partial' THEN 'summary_failed'
    WHEN jobs_now.failed_count > 0 THEN 'note_failed'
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
) AS jobs_now;
