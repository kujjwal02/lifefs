-- The token that created a chat owns it. A chat made before owners existed has none; only an
-- admin token opens it.
ALTER TABLE chats ADD COLUMN owner_token_id uuid REFERENCES api_tokens (id);
CREATE INDEX chats_owner_token_id ON chats (owner_token_id, created_at);

-- The meetings each step's body copies text from: tool arguments, tool results and answer
-- citations. A step that names a deleted meeting is hidden, and the meeting's purge deletes it.
CREATE TABLE chat_step_meetings (
  chat_id uuid NOT NULL,
  seq bigint NOT NULL,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  PRIMARY KEY (chat_id, seq, meeting_id),
  FOREIGN KEY (chat_id, seq) REFERENCES chat_steps (chat_id, seq) ON DELETE CASCADE
);
CREATE INDEX chat_step_meetings_meeting_id ON chat_step_meetings (meeting_id);
