-- A note transcription record: how mc transcribed a transcript read from its note (decision 99).
ALTER TABLE import_records DROP CONSTRAINT import_records_record_kind_check;
ALTER TABLE import_records ADD CONSTRAINT import_records_record_kind_check CHECK (record_kind IN (
  'meet-line', 'huddle-line', 'calendar-match-observation',
  'legacy-meeting', 'calendar-match', 'extraction', 'transcript', 'note-transcription',
  'stt-cache-entry', 'media-index', 'projection', 'tombstone', 'secret'
));

-- How mc transcribed a transcript `lifefs import mc` read from its note: the note's
-- `transcription*` front matter keys as a `lifefs_core::legacy::LegacyTranscription`. A render
-- of the imported meeting writes them back (decision 99).
CREATE TABLE legacy_mc_transcriptions (
  meeting_id uuid PRIMARY KEY REFERENCES legacy_mc_meetings (meeting_id),
  transcription jsonb NOT NULL
    CHECK (transcription->>'kind' IN ('captions', 'pending', 'captions_kept', 'speech')),
  imported_at timestamptz NOT NULL DEFAULT now()
);

-- The invitees of mc's frozen calendar match, so the extraction and the render of an imported
-- meeting name them as mc did. The import fills it from the match's mc-legacy snapshot
-- observation: `event.invited[].name`, or `event.attendees[].name` in snapshots mc stored before
-- it split invitees from joiners.
ALTER TABLE calendar_matches
  ADD COLUMN invited_names jsonb NOT NULL DEFAULT '[]'
    CHECK (jsonb_typeof(invited_names) = 'array');

UPDATE calendar_matches c
SET invited_names = COALESCE(
  jsonb_path_query_array(
    COALESCE(o.body->'event'->'invited', o.body->'event'->'attendees'),
    '$[*].name ? (@.type() == "string")'),
  '[]')
FROM observations o
WHERE o.source_id = 'mc-legacy' AND o.external_id = c.observation_external_id
  AND c.outcome = 'matched';

ALTER TABLE calendar_matches ALTER COLUMN invited_names DROP DEFAULT;
