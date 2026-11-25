-- The owner's own notes on a meeting ("Your notes"). Append-only: one row per save, and the
-- newest revision wins. A save names the revision it read, so two editors cannot overwrite each
-- other. Blank markdown is a saved, cleared note, not a missing one.
CREATE TABLE owner_notes (
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  revision integer NOT NULL CHECK (revision >= 1),
  markdown text NOT NULL,
  written_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (meeting_id, revision)
);
