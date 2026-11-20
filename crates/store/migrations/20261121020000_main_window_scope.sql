-- The `main_window` token scope (decision 68): the desktop's main window gets its own token.
ALTER TABLE api_tokens DROP CONSTRAINT api_tokens_scopes_check;
ALTER TABLE api_tokens ADD CONSTRAINT api_tokens_scopes_check CHECK (
  cardinality(scopes) > 0
  AND scopes <@ ARRAY['device', 'admin', 'agent_read', 'agent_control', 'main_window']::text[]
);
