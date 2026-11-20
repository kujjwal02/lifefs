-- Decision 76: a render reapplies each stored correction to the new note. A correction revision
-- keeps its old and new text here, so a later render can replay it. Corrections made before this
-- table existed get their texts from the revision before them, at the end of this file.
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
  outcome text NOT NULL CHECK (
    outcome IN ('applied', 'old_text_missing', 'old_text_repeated', 'breaks_note_shape')),
  -- Set only for `old_text_repeated`.
  occurrence_count integer CHECK ((outcome = 'old_text_repeated') = (occurrence_count IS NOT NULL)),
  PRIMARY KEY (meeting_id, rendered_revision, correction_revision),
  FOREIGN KEY (meeting_id, rendered_revision) REFERENCES note_revisions (meeting_id, revision),
  FOREIGN KEY (meeting_id, correction_revision)
    REFERENCES note_corrections (meeting_id, revision)
);

-- The changed lines of each older correction: the revisions minus their common start and end,
-- widened to whole lines so the old text likely occurs once in a later render. The old text is
-- never empty: an insertion takes a neighbouring line. The searches halve the length each time, so a long note costs a few comparisons.
DO $$
DECLARE
  edit record;
  before_length integer;
  after_length integer;
  shorter integer;
  low integer;
  high integer;
  middle integer;
  prefix integer;
  suffix integer;
  newline integer;
BEGIN
  FOR edit IN
    SELECT r.meeting_id, r.revision, p.markdown AS before_text, r.markdown AS after_text
    FROM note_revisions r
    JOIN note_revisions p ON p.meeting_id = r.meeting_id AND p.revision = r.revision - 1
    WHERE r.origin IN ('user_edit', 'agent_edit') AND p.markdown <> r.markdown AND p.markdown <> ''
  LOOP
    before_length := length(edit.before_text);
    after_length := length(edit.after_text);
    shorter := least(before_length, after_length);
    low := 0;
    high := shorter;
    WHILE low < high LOOP
      middle := (low + high + 1) / 2;
      IF left(edit.before_text, middle) = left(edit.after_text, middle) THEN
        low := middle;
      ELSE
        high := middle - 1;
      END IF;
    END LOOP;
    prefix := low;
    low := 0;
    high := shorter - prefix;
    WHILE low < high LOOP
      middle := (low + high + 1) / 2;
      IF right(edit.before_text, middle) = right(edit.after_text, middle) THEN
        low := middle;
      ELSE
        high := middle - 1;
      END IF;
    END LOOP;
    suffix := low;
    newline := strpos(reverse(left(edit.before_text, prefix)), E'\n');
    prefix := CASE WHEN newline = 0 THEN 0 ELSE prefix - newline + 1 END;
    newline := strpos(right(edit.before_text, suffix), E'\n');
    suffix := CASE WHEN newline = 0 THEN 0 ELSE suffix - newline + 1 END;
    -- An inserted line takes the whole line before it, or after it at the start, as old text.
    IF before_length - prefix - suffix = 0 THEN
      IF prefix > 0 THEN
        newline := strpos(reverse(left(edit.before_text, prefix - 1)), E'\n');
        prefix := CASE WHEN newline = 0 THEN 0 ELSE prefix - newline END;
      ELSE
        newline := strpos(substr(right(edit.before_text, suffix), 2), E'\n');
        suffix := CASE WHEN newline = 0 THEN 0 ELSE suffix - newline END;
      END IF;
    END IF;
    INSERT INTO note_corrections (meeting_id, revision, old_text, new_text) VALUES (
      edit.meeting_id, edit.revision,
      substr(edit.before_text, prefix + 1, before_length - prefix - suffix),
      substr(edit.after_text, prefix + 1, after_length - prefix - suffix));
  END LOOP;
END $$;
