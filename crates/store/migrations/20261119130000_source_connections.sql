-- One row per source connection: its lifecycle state and the cursor of its last finished pull.
-- `source_kind` has no CHECK list: the code parses it through SourceKind on read, so a new
-- source needs no migration here.
CREATE TABLE source_connections (
  source_kind text NOT NULL CHECK (source_kind <> ''),
  -- The account for sources that have one, such as a calendar's email; '' for single-instance
  -- sources.
  account text NOT NULL,
  -- ConnectionState as JSON, tagged by "state".
  state jsonb NOT NULL
    CHECK (state ->> 'state' IN ('needs_auth', 'healthy', 'degraded', 'paused')),
  cursor jsonb,
  last_attempt_at timestamptz,
  last_success_at timestamptz,
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (source_kind, account)
);
