-- Decision 76: a render reapplies each stored correction to the new note. A correction revision
-- keeps its old and new text here, so a later render can replay it. Corrections made before this
-- table existed kept no text and are not replayed.
CREATE TABLE note_corrections (
  meeting_id uuid NOT NULL,
  -- The revision the correction made.
  revision integer NOT NULL,
  old_text text NOT NULL CHECK (old_text <> ''),
  new_text text NOT NULL,
  PRIMARY KEY (meeting_id, revision),
  FOREIGN KEY (meeting_id, revision) REFERENCES note_revisions (meeting_id, revision)
);

-- Append-only: what each render did with each stored correction. The rows of the newest
-- `rendered` revision say which corrections no longer apply, and the meeting reports those.
CREATE TABLE note_correction_replays (
  meeting_id uuid NOT NULL,
  rendered_revision integer NOT NULL,
  correction_revision integer NOT NULL,
  outcome text NOT NULL CHECK (outcome IN ('applied', 'old_text_missing', 'old_text_repeated')),
  -- Set only for `old_text_repeated`.
  occurrence_count integer CHECK ((outcome = 'old_text_repeated') = (occurrence_count IS NOT NULL)),
  PRIMARY KEY (meeting_id, rendered_revision, correction_revision),
  FOREIGN KEY (meeting_id, rendered_revision) REFERENCES note_revisions (meeting_id, revision),
  FOREIGN KEY (meeting_id, correction_revision)
    REFERENCES note_corrections (meeting_id, revision)
);
