-- `state` holds core's SourceConnection, which records when each state began. Rows written
-- before carry no `since`; their last update is the best known start.
UPDATE source_connections
SET state = state || jsonb_build_object(
  'since', to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')
)
WHERE NOT state ? 'since';

ALTER TABLE source_connections ADD CONSTRAINT source_connections_state_since
  CHECK (state ? 'since');
