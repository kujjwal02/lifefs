-- One row per meeting a reprocess runs on. The model call sits outside the meeting hold, so
-- without the row two reprocess runs on one meeting would both call the model. A run claims the
-- row under the meeting hold and deletes it when it ends. `leased_until` lets a run whose process
-- died stop blocking the meeting.
CREATE TABLE meeting_reprocess_runs (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  run_id uuid NOT NULL,
  leased_until timestamptz NOT NULL
);
