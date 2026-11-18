-- Layer 2 meetings, and one job row per (meeting, step) (decision 24). The job state lives in
-- `state`; the other state columns hold that state's values, and CHECK constraints tie them to it.
CREATE TABLE meetings (
  id uuid PRIMARY KEY,
  source_kind text NOT NULL
    CHECK (source_kind IN ('meet', 'slack-huddle', 'transcriptonic', 'mc-legacy')),
  source_id text NOT NULL,
  stream_key text NOT NULL,
  -- Null when the source gave none, as some mc rows.
  title text,
  started_at timestamptz NOT NULL,
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  pipeline_version text NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (source_id, stream_key)
);

CREATE TABLE jobs (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  kind text NOT NULL CHECK (kind IN ('transcribe', 'match_calendar', 'extract', 'render_note')),
  state text NOT NULL CHECK (
    state IN ('queued', 'leased', 'waiting_retry', 'succeeded', 'failed', 'cancelled')
  ),
  input_revision bigint NOT NULL CHECK (input_revision >= 1),
  lease_token uuid,
  leased_at timestamptz,
  lease_expires_at timestamptz,
  wait_kind text CHECK (wait_kind IN ('transient', 'network', 'resource_held', 'out_of_run_time')),
  -- When a queued or waiting job is due. Kept for other states as the last due time.
  run_after timestamptz NOT NULL DEFAULT now(),
  failure_kind text CHECK (failure_kind IN ('transient', 'needs_user', 'needs_code_fix')),
  failure_pipeline_version text,
  -- Decision 19: one counter per wait kind, kept across leases.
  transient_tries integer NOT NULL DEFAULT 0 CHECK (transient_tries >= 0),
  network_tries integer NOT NULL DEFAULT 0 CHECK (network_tries >= 0),
  resource_held_tries integer NOT NULL DEFAULT 0 CHECK (resource_held_tries >= 0),
  out_of_run_time_tries integer NOT NULL DEFAULT 0 CHECK (out_of_run_time_tries >= 0),
  lease_expiries integer NOT NULL DEFAULT 0 CHECK (lease_expiries >= 0),
  -- Compared with the next failure's text to tell a repeat. Never logged.
  last_error text,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (meeting_id, kind),
  CHECK (
    (state = 'leased')
    = (lease_token IS NOT NULL AND leased_at IS NOT NULL AND lease_expires_at IS NOT NULL)
  ),
  CHECK ((state = 'waiting_retry') = (wait_kind IS NOT NULL)),
  CHECK ((state = 'failed') = (failure_kind IS NOT NULL AND failure_pipeline_version IS NOT NULL))
);

CREATE INDEX jobs_due ON jobs (run_after, id) WHERE state IN ('queued', 'waiting_retry');
CREATE INDEX jobs_lease_expiry ON jobs (lease_expires_at, id) WHERE state = 'leased';

-- Append only: one row per accepted `step` result.
CREATE TABLE job_transitions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  job_id bigint NOT NULL REFERENCES jobs (id),
  at timestamptz NOT NULL,
  from_state text NOT NULL CHECK (
    from_state IN ('queued', 'leased', 'waiting_retry', 'succeeded', 'failed', 'cancelled')
  ),
  to_state text NOT NULL CHECK (
    to_state IN ('queued', 'leased', 'waiting_retry', 'succeeded', 'failed', 'cancelled')
  ),
  cause text NOT NULL CHECK (cause IN (
    'lease_taken', 'lease_renewed', 'lease_expired', 'step_succeeded', 'step_failed',
    'retry_due', 'input_revised', 'pipeline_deployed', 'user_acted', 'manual_retry',
    'cancel_requested'
  )),
  -- The serde form of core's JobEvent. Holds no content.
  event jsonb NOT NULL,
  input_revision bigint NOT NULL
);

CREATE INDEX job_transitions_job ON job_transitions (job_id, id);
