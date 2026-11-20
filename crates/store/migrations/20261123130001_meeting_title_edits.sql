-- The owner's titles, append-only, oldest first: the one source of an owner title. A meeting
-- whose title source is `user` takes the newest row's title. `edited_at` keeps when each was set,
-- for an audit; no reader shows the history yet. The meeting purge (decision 65) deletes the rows
-- with the rest of the meeting's content.
CREATE TABLE meeting_title_edits (
  id bigserial PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  title text NOT NULL CHECK (title <> ''),
  edited_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX meeting_title_edits_newest ON meeting_title_edits (meeting_id, id DESC);

-- An owner title stored before this table existed becomes its first row. Its `edited_at` is the
-- migration time, a bound after the real edit.
INSERT INTO meeting_title_edits (meeting_id, title)
SELECT id, title FROM meetings WHERE title_source = 'user' AND title IS NOT NULL;
