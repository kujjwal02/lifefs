-- A generated title that failed is tried again by the pipeline sweep, with a growing wait, up to
-- a fixed number of tries. One row per untitled meeting whose last title call failed; a stored
-- title or a later success deletes it. The row holds no content.
CREATE TABLE meeting_title_retries (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  failed_attempts integer NOT NULL CHECK (failed_attempts >= 1),
  retry_after timestamptz NOT NULL
);

CREATE INDEX meeting_title_retries_due ON meeting_title_retries (retry_after);
