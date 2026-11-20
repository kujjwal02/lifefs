-- `drive.enabled` left the settings document: nothing read it, and the archive switch is
-- `media.archive_enabled`. The document refuses unknown fields, so the key is removed here.
--
-- `media.archive_enabled` now needs `drive.account`. A document with the archive on and no
-- Drive account names its first Google account, whose grant the Drive token route already
-- used. With no Google account either, the archive could not run, so it is turned off.
UPDATE settings
SET document = document #- '{drive,enabled}',
    revision = revision + 1,
    updated_at = now()
WHERE document #> '{drive,enabled}' IS NOT NULL;

UPDATE settings
SET document = jsonb_set(document, '{drive,account}', document #> '{google,accounts,0}', true),
    revision = revision + 1,
    updated_at = now()
WHERE (document #>> '{media,archive_enabled}')::boolean IS TRUE
  AND document #>> '{drive,account}' IS NULL
  AND document #> '{google,accounts,0}' IS NOT NULL;

UPDATE settings
SET document = jsonb_set(document, '{media,archive_enabled}', 'false'::jsonb),
    revision = revision + 1,
    updated_at = now()
WHERE (document #>> '{media,archive_enabled}')::boolean IS TRUE
  AND document #>> '{drive,account}' IS NULL;
