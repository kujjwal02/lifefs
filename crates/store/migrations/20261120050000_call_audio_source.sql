-- Call audio lines (capture times and speech-to-text windows) are observations from a new source
-- kind. A meeting never has this kind: it keeps the kind of the source that opened its call.
ALTER TABLE observations DROP CONSTRAINT observations_source_kind_check;
ALTER TABLE observations ADD CONSTRAINT observations_source_kind_check
  CHECK (source_kind IN ('meet', 'slack-huddle', 'google-calendar', 'mc-legacy', 'call-audio'));
