-- Ask chats. A chat has one turn lifecycle (`lifefs_core::ChatTurn`); its steps are append-only.
CREATE TABLE chats (
  id uuid PRIMARY KEY,
  turn text NOT NULL DEFAULT 'idle' CHECK (turn IN ('idle', 'running', 'cancelling', 'failed')),
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- One row per question, tool call, tool result, answer or failure, in order. Never updated.
CREATE TABLE chat_steps (
  chat_id uuid NOT NULL REFERENCES chats (id) ON DELETE CASCADE,
  seq bigint NOT NULL CHECK (seq >= 1),
  kind text NOT NULL CHECK (kind IN ('question', 'tool_call', 'tool_result', 'answer', 'failure')),
  body jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (chat_id, seq)
);
