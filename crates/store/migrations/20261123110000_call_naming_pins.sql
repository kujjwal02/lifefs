-- Decision 98: once the owner confirms any speaker of a call, the diarization line that numbered
-- the call's speakers then stays the call's naming line. A call with no row is still open: the
-- rule in `call_audio::naming` picks its line. A row is never updated or deleted, and a call is
-- never deleted, so the pin outlives every later line. A voice redaction rewrites the pinned
-- observation in place and keeps its id.
CREATE TABLE call_naming_pins (
  call_id uuid PRIMARY KEY REFERENCES calls (id),
  observation_id uuid NOT NULL REFERENCES observations (id),
  pinned_at timestamptz NOT NULL DEFAULT now()
);
