-- Decision 65: a delete hides the meeting at once, and 30 days later a purge erases its content.
-- Until the purge the delete can be undone. A row in `meeting_deletions` still means "hidden",
-- so every read that hides a deleted meeting stays as it is; an undo deletes the row.
-- `state` is the store's `MeetingErasure`: `hidden` until the purge is due, `content_erased`
-- once the transcript, extraction, note, exports and observation content are gone and the
-- media erase is asked for, `purged` once the media is gone too.
ALTER TABLE meeting_deletions
  ADD COLUMN state text NOT NULL DEFAULT 'hidden'
    CHECK (state IN ('hidden', 'content_erased', 'purged')),
  ADD COLUMN purge_after timestamptz,
  ADD COLUMN content_erased_at timestamptz,
  ADD COLUMN purged_at timestamptz;

-- A meeting deleted under decision 57 kept its content; it gets the 30 days from its delete.
UPDATE meeting_deletions SET purge_after = deleted_at + interval '30 days';

ALTER TABLE meeting_deletions
  ALTER COLUMN purge_after SET NOT NULL,
  ADD CHECK (purge_after > deleted_at),
  ADD CHECK ((state = 'hidden') = (content_erased_at IS NULL)),
  ADD CHECK ((state = 'purged') = (purged_at IS NOT NULL));

CREATE INDEX meeting_deletions_due ON meeting_deletions (state, purge_after);

-- Append-only: one row per accepted step of a meeting's `MeetingErasure`. `shown` is the state
-- with no `meeting_deletions` row, so a delete, an undo and a second delete all leave a trace.
CREATE TABLE meeting_erasure_transitions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  from_state text NOT NULL CHECK (from_state IN ('shown', 'hidden', 'content_erased', 'purged')),
  to_state text NOT NULL CHECK (to_state IN ('shown', 'hidden', 'content_erased', 'purged')),
  at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX meeting_erasure_transitions_meeting ON meeting_erasure_transitions (meeting_id, id);

-- The observations a delete hides, by the meeting's input and the call audio lines its call
-- owns. Search leaves them out until an undo removes the rows; the purge erases them.
CREATE TABLE meeting_deletion_observations (
  meeting_id uuid NOT NULL REFERENCES meeting_deletions (meeting_id) ON DELETE CASCADE,
  observation_id uuid NOT NULL REFERENCES observations (id),
  PRIMARY KEY (meeting_id, observation_id)
);

CREATE INDEX meeting_deletion_observations_observation
  ON meeting_deletion_observations (observation_id);

-- The second exception to immutable observations, after decision 58: the purge of a deleted
-- meeting replaces each of its observations with a body that holds no content. One row per
-- erased observation, with a UTC time and no content.
CREATE TABLE observation_erasures (
  observation_id uuid PRIMARY KEY REFERENCES observations (id),
  meeting_id uuid NOT NULL REFERENCES meetings (id),
  erased_at timestamptz NOT NULL DEFAULT now()
);
