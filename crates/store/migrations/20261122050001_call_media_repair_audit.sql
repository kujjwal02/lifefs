-- Migration 20261121050000 moved records with a bad Drive folder id from `archived` back to
-- `finalized` and wrote no transition row, because the transitions table came after it. This
-- writes that row, at the time that migration ran. The event `archive_id_repaired` is a
-- migration repair, not a lifecycle move: no `step` makes it, and core's CallMediaEvent does not
-- list it.
ALTER TABLE call_media_transitions DROP CONSTRAINT call_media_transitions_event_check;
ALTER TABLE call_media_transitions ADD CONSTRAINT call_media_transitions_event_check
  CHECK (event IN ('finalize_started', 'finalize_succeeded', 'finalize_failed',
    'archive_verified', 'restored', 'purge_due', 'archive_id_repaired'));

-- A repaired record: its stored media_archived line, received before the repair, names an id
-- that is no Drive id, and its media_finalized line came before that archive line. Intake then
-- applied the archive line on arrival, so the record was `archived`. An archive line that came
-- before its finalize line was applied only if a purge sweep ran later; that record gets no row,
-- since no stored fact says it was ever archived.
INSERT INTO call_media_transitions (call_id, at, from_state, to_state, event)
SELECT cm.call_id, repair.installed_on, 'archived', 'finalized', 'archive_id_repaired'
FROM call_media cm
JOIN _sqlx_migrations repair ON repair.version = 20261121050000
JOIN observations archive
  ON archive.source_id = 'call-audio'
 AND archive.external_id = cm.call_key || ':media_archived:-:'
                           || trunc(extract(epoch FROM cm.media_at) * 1000)::bigint
JOIN observations finalize
  ON finalize.source_id = 'call-audio'
 AND finalize.external_id = cm.call_key || ':media_finalized:-:'
                            || trunc(extract(epoch FROM cm.media_at) * 1000)::bigint
WHERE archive.received_at < repair.installed_on
  AND finalize.received_at < archive.received_at
  AND (archive.body ->> 'drive_folder_id') !~ '^[A-Za-z0-9_-]+$';

-- The replay of stored media lines reads these kinds only. The index holds only them, so a
-- sweep reads the media lines and not every call-audio line. Its predicate matches the replay
-- query's literal filter.
CREATE INDEX observations_replayed_media_lines ON observations (external_id)
  WHERE source_id = 'call-audio'
    AND body ->> 'type' IN
      ('media_finalize_failed', 'media_finalized', 'media_archived', 'media_restored');
