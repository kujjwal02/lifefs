-- One row per reminder stage of one calendar occurrence (mrec spec 7.3). A desktop inserts the
-- row to claim the stage before it submits the notification, so a crash between the two never
-- shows a stage twice. `occurrence_key` is SHA-256 of the event id and start time: no title,
-- invitee or link is stored here. All times are UTC.
CREATE TABLE reminder_deliveries (
  occurrence_key  TEXT NOT NULL CHECK (occurrence_key ~ '^[0-9a-f]{64}$'),
  stage           TEXT NOT NULL CHECK (stage IN ('at_start', 'five_minutes_in')),
  state           TEXT NOT NULL
    CHECK (state IN ('claimed', 'delivered', 'retry_waiting', 'gave_up')),
  -- Claims made so far, the first one included.
  attempts        SMALLINT NOT NULL CHECK (attempts BETWEEN 1 AND 3),
  -- The stage may be claimed again from this time.
  retry_at        TIMESTAMPTZ,
  -- The end of the stage's band. A rejected delivery is retried only before it.
  stage_closes_at TIMESTAMPTZ NOT NULL,
  claimed_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (occurrence_key, stage),
  CONSTRAINT reminder_deliveries_retry_at_with_state
    CHECK ((state = 'retry_waiting') = (retry_at IS NOT NULL))
);
-- The due read loads the rows of the stages open now; older rows are history.
CREATE INDEX reminder_deliveries_by_close ON reminder_deliveries (stage_closes_at);
