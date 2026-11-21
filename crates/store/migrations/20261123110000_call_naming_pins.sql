-- Decision 98: once the owner confirms any speaker of a call, the diarization line that numbered
-- the call's speakers then stays the call's naming line. A call with no row is open: the rule in
-- `call_audio::naming` picks its line. The row is the pin's one transition, open to pinned, with
-- its time and cause; it is never updated or deleted. A voice redaction rewrites the pinned
-- observation in place and keeps its id. No code deletes an observation or a call; one that did
-- would have to drop the pin first, and these foreign keys refuse it until then.
CREATE TABLE call_naming_pins (
  call_id uuid PRIMARY KEY REFERENCES calls (id),
  observation_id uuid NOT NULL REFERENCES observations (id),
  cause text NOT NULL CHECK (cause IN ('owner_confirmed', 'backfill')),
  pinned_at timestamptz NOT NULL DEFAULT now()
);
