-- Google Drive's sign-in state for the media archive (decision 77): one connection, apart from
-- the calendar accounts. `state` is core's SourceConnection as JSON, tagged by "state", for the
-- grant of `account`. The Drive token route writes both on each token request. `account` is
-- NULL when no Google account is set at all.
CREATE TABLE drive_connection (
  id smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  account text CHECK (account <> ''),
  state jsonb NOT NULL
    CHECK (state ->> 'state' IN ('needs_auth', 'healthy', 'degraded', 'paused') AND state ? 'since'),
  updated_at timestamptz NOT NULL DEFAULT now()
);
