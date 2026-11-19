-- The title a note's file name came from. A name made from a title the source withheld during a
-- pause (decision 54) moves once to the captured title's name; any other name stays, since other
-- notes link to it by name. Notes written before this column keep their names.
ALTER TABLE note_projections
  ADD COLUMN note_path_title_source text NOT NULL DEFAULT 'captured'
    CHECK (note_path_title_source IN ('withheld', 'captured'));
