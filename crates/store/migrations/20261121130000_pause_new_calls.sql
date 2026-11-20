-- A pause stops new calls from starting and never reaches inside a call (decision 72). The Mac
-- that records Meet and Slack huddles owns their pause, so the server keeps no switch log, and a
-- Meet or huddle connection the server still holds as paused becomes healthy. No line carries a
-- withheld title any more, so the columns that ordered and moved titles go too.
DROP TABLE source_switches;

UPDATE source_connections
SET state = jsonb_build_object(
      'state', 'healthy',
      'since', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')),
    updated_at = now()
WHERE source_kind IN ('meet', 'slack-huddle')
  AND state->>'state' = 'paused';

ALTER TABLE calls DROP COLUMN title_at;

ALTER TABLE note_projections DROP COLUMN note_path_title_source;
