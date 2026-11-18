-- Google Calendar events are observations from a new source kind.
ALTER TABLE observations DROP CONSTRAINT observations_source_kind_check;
ALTER TABLE observations ADD CONSTRAINT observations_source_kind_check
  CHECK (source_kind IN ('meet', 'slack-huddle', 'google-calendar', 'mc-legacy'));

ALTER TABLE meetings DROP CONSTRAINT meetings_source_kind_check;
ALTER TABLE meetings ADD CONSTRAINT meetings_source_kind_check
  CHECK (source_kind IN ('meet', 'slack-huddle', 'google-calendar', 'mc-legacy'));
