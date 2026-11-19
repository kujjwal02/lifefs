-- A retry releases a hold for the whole meeting: every cancelled job on the hold revision takes
-- ManualRetry in one transaction, so no cancelled job is left to keep the meeting held. The
-- view's `job_id` is the tray's Retry target only.
COMMENT ON VIEW meeting_holds IS
  'A meeting a person cancelled and nobody retried: a cancelled job on the newest revision any '
  'of its jobs reached. job_id is the tray Retry target; a retry requeues every cancelled job '
  'on input_revision.';
