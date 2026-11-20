-- A media_archived line with an empty Drive folder id made an `archived` record with no receipt.
-- Such a record goes back to `finalized`; the desktop's next archive line moves it again. A
-- `purged` record whose files are already deleted is left, and the CHECK below then stops the
-- migration, since nothing can rebuild its archive.
UPDATE call_media
SET state = 'finalized', drive_folder_id = NULL, archived_at = NULL, purge_marked_at = NULL
WHERE btrim(drive_folder_id) = '' AND purged_at IS NULL;

-- The store refuses an id of blanks too, so the CHECK matches it.
ALTER TABLE call_media ADD CONSTRAINT call_media_drive_folder_id_not_empty
  CHECK (btrim(drive_folder_id) <> '');

-- Every state change of a media record, with the event that made it: the purge audit among
-- them. `call_media.purged_at` records when the desktop reported the delete.
CREATE TABLE call_media_transitions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  call_id uuid NOT NULL REFERENCES calls (id) ON DELETE CASCADE,
  at timestamptz NOT NULL DEFAULT now(),
  from_state text NOT NULL CHECK (from_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purged', 'finalize_failed')),
  to_state text NOT NULL CHECK (to_state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purged', 'finalize_failed')),
  -- core's CallMediaEvent.
  event text NOT NULL CHECK (event IN ('finalize_started', 'finalize_succeeded', 'finalize_failed',
    'archive_verified', 'restored', 'purge_due'))
);

CREATE INDEX call_media_transitions_by_call ON call_media_transitions (call_id, at);
