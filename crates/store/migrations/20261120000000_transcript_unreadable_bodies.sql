-- How many stored bodies the parser skipped as unreadable when it made the transcript. A deploy
-- of a newer pipeline version runs the step again on a meeting with a count above 0, because
-- the newer parser may read those bodies. Rows made before this column have no known count and
-- stay at 0.
ALTER TABLE meeting_transcripts
  ADD COLUMN unreadable_bodies integer NOT NULL DEFAULT 0 CHECK (unreadable_bodies >= 0);
