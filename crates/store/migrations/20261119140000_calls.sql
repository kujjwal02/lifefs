-- Calls, the session-to-call link, and the observation set each meeting revision reads. A
-- source's reader state (the huddle reader's resume point) is the `cursor` of its
-- `source_connections` row.
-- A call's state is core's `Call` as JSON; `state` repeats its tag for filters and indexes.
CREATE TABLE calls (
  id uuid PRIMARY KEY,
  source_kind text NOT NULL CHECK (source_kind IN ('meet', 'slack-huddle')),
  -- The Meet code or the huddle id. A later session with the same key may rejoin the call.
  meeting_key text NOT NULL CHECK (meeting_key <> ''),
  -- Null when the source gave none.
  title text,
  state text NOT NULL CHECK (state IN ('detected', 'recording', 'paused', 'ended')),
  call jsonb NOT NULL,
  started_at timestamptz NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (call ->> 'state' = state)
);

CREATE INDEX calls_open ON calls (started_at) WHERE state <> 'ended';
CREATE INDEX calls_by_key ON calls (source_kind, meeting_key, started_at DESC);
CREATE INDEX calls_recent ON calls (started_at DESC);

-- One row per source stream (a Meet tab session, a huddle id). A table, not an observations
-- column: observations are immutable, and a session links once while it has many lines.
CREATE TABLE call_sessions (
  source_kind text NOT NULL CHECK (source_kind IN ('meet', 'slack-huddle')),
  stream_key text NOT NULL CHECK (stream_key <> ''),
  call_id uuid NOT NULL REFERENCES calls (id),
  linked_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (source_kind, stream_key)
);

CREATE INDEX call_sessions_call ON call_sessions (call_id);

-- Append only: one row per accepted `step` that changed the state name. Heard lines that keep the
-- state only move `last_heard_at` in `calls.call`.
CREATE TABLE call_transitions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  call_id uuid NOT NULL REFERENCES calls (id),
  at timestamptz NOT NULL,
  from_state text NOT NULL CHECK (from_state IN ('detected', 'recording', 'paused', 'ended')),
  to_state text NOT NULL CHECK (to_state IN ('detected', 'recording', 'paused', 'ended')),
  cause text NOT NULL CHECK (cause IN (
    'heard', 'pause_requested', 'resume_requested', 'source_ended', 'idle_checked',
    'user_stopped', 'app_restarted', 'rejoined'
  )),
  -- The serde form of core's CallEvent. Holds no content.
  event jsonb NOT NULL,
  -- The observation that caused it. Null for the sweeper, the tray Stop and the restart.
  observation_id uuid REFERENCES observations (id),
  recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX call_transitions_call ON call_transitions (call_id, id);

-- The observations one revision of a meeting reads, frozen when its call ended. A rejoin and a
-- second end add the next revision.
CREATE TABLE meeting_inputs (
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  observation_id uuid NOT NULL REFERENCES observations (id),
  PRIMARY KEY (meeting_id, input_revision, observation_id)
);
