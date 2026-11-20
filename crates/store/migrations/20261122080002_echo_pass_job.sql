-- The echo pass is its own job kind (decision 90): it judges a revision's merge beside the
-- chain, so a transcript never waits for the model runner.
ALTER TABLE jobs DROP CONSTRAINT jobs_kind_check;
ALTER TABLE jobs ADD CONSTRAINT jobs_kind_check
  CHECK (kind IN ('transcribe', 'match_calendar', 'extract', 'render_note', 'echo_pass'));
