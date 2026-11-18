-- Notes lifefs owns (cutover section 4). Hashes come from mc's database, never from the file on
-- disk, so a user edit made before the import still reads as an edit.
CREATE TABLE projections (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  -- Relative to the vault root, `/`-separated.
  note_path text NOT NULL UNIQUE CHECK (note_path <> ''),
  note_sha256 bytea NOT NULL CHECK (octet_length(note_sha256) = 32),
  -- Whole-note hashes of writes mc started but did not confirm.
  pending_sha256s bytea[] NOT NULL DEFAULT '{}',
  pipeline_version text NOT NULL CHECK (pipeline_version <> ''),
  recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE projection_sections (
  projection_id bigint NOT NULL REFERENCES projections (id),
  section text NOT NULL CHECK (section IN (
    'details', 'summary', 'decisions', 'action-items', 'open-questions', 'my-commitments',
    'caption-fixes', 'transcript', 'recording'
  )),
  sha256 bytea NOT NULL CHECK (octet_length(sha256) = 32),
  PRIMARY KEY (projection_id, section)
);

-- A note the user deleted is never written again.
CREATE TABLE projection_tombstones (
  note_path text PRIMARY KEY CHECK (note_path <> ''),
  legacy_mc_id bigint,
  reason text NOT NULL DEFAULT 'deleted_by_user'
    CHECK (reason IN ('deleted_by_user', 'merged_away')),
  recorded_at timestamptz NOT NULL DEFAULT now()
);
