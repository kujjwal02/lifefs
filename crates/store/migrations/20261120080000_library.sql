-- The meeting library: who named a meeting, user deletions, note revisions and exported files.

-- `captured`: the source or the calendar gave the title. `generated`: a model wrote it for an
-- untitled call. `user`: the owner typed it; no later step replaces it.
ALTER TABLE meetings
  ADD COLUMN title_source text NOT NULL DEFAULT 'captured'
  CHECK (title_source IN ('captured', 'generated', 'user'));

-- A meeting the owner deleted. The library hides it. Observations are immutable and stay; media
-- files follow the `CallMedia` lifecycle only.
CREATE TABLE meeting_deletions (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  deleted_at timestamptz NOT NULL DEFAULT now()
);

-- Append-only: every text a meeting's note had. Revision 1 is the rendered note; a correction
-- adds the next revision and never rewrites a row.
CREATE TABLE note_revisions (
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  revision integer NOT NULL CHECK (revision >= 1),
  origin text NOT NULL CHECK (origin IN ('rendered', 'user_edit', 'agent_edit')),
  markdown text NOT NULL,
  made_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, revision)
);

-- Append-only: one row per markdown file an export wrote.
CREATE TABLE projection_files (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  note_revision integer NOT NULL CHECK (note_revision >= 1),
  file_path text NOT NULL CHECK (file_path LIKE '/%'),
  -- Hex SHA-256 of the file as written.
  file_sha256 text NOT NULL CHECK (length(file_sha256) = 64),
  file_bytes bigint NOT NULL CHECK (file_bytes >= 0),
  exported_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX projection_files_meeting ON projection_files (meeting_id, id DESC);
