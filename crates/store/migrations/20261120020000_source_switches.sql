-- The user's pause and resume of each source, as a log (decision 54). The connection state says
-- whether a source is paused now; the log says whether it was paused when a line was captured,
-- so intake refuses content captured in a pause that has since ended. A source paused before
-- this log existed starts it with its pause.
CREATE TABLE source_switches (
  id          BIGSERIAL PRIMARY KEY,
  source_kind TEXT NOT NULL,
  account     TEXT NOT NULL,
  switched_to TEXT NOT NULL CHECK (switched_to IN ('paused', 'recording')),
  at          TIMESTAMPTZ NOT NULL,
  recorded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX source_switches_by_source ON source_switches (source_kind, at DESC, id DESC);

INSERT INTO source_switches (source_kind, account, switched_to, at)
SELECT source_kind, account, 'paused', (state->>'since')::timestamptz
FROM source_connections
WHERE state->>'state' = 'paused';
