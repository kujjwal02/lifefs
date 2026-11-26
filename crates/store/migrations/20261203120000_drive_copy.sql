-- The Drive copy as one closed value (decision 109): off, or on to the one account whose Drive
-- keeps new recordings. A row in `google_drive_copy` is "on to `keeper`"; no row is "off". The
-- settings switch `media.archive_enabled` leaves the document, so "on with no keeper" cannot be
-- stored, and removing the keeper's account turns the copy off through the foreign key.
--
-- Each archived copy records the account whose Drive holds it, so an erase, a restore or a purge
-- check asks that account's Drive after the keeper changes.
--
-- Each grant records where its scope list came from. The migration `google_accounts` assumed the
-- scopes of every token it moved; the server's start asks Google once for each assumed grant and
-- stores the scopes its reply lists.
--
-- Every Google account gets its calendar connection here: the accounts module adds and removes
-- these rows, and a pull no longer adds one.
--
-- Every statement reads only what is there, so the migration runs on any stored shape: no
-- keeper, no archived copy, no settings row, or no accounts.

-- Copies made before this migration went to the account that kept recordings then.
ALTER TABLE call_media
  ADD COLUMN drive_account text CHECK (strpos(drive_account, '@') > 0);
COMMENT ON COLUMN call_media.drive_account IS
  'The Google account whose Drive holds the copy, as the media_archived line named it. NULL: the line named none and no account kept recordings at the migration.';
UPDATE call_media
SET drive_account = keeper.email
FROM google_recordings_keeper AS keeper
WHERE call_media.drive_folder_id IS NOT NULL;

-- The keeper stays only while the old switch was on.
DELETE FROM google_recordings_keeper
WHERE NOT EXISTS (
  SELECT 1 FROM settings
  WHERE settings.id AND settings.document -> 'media' -> 'archive_enabled' = 'true'::jsonb
);
ALTER TABLE google_recordings_keeper RENAME TO google_drive_copy;
ALTER TABLE google_drive_copy RENAME COLUMN email TO keeper;
ALTER TABLE google_drive_copy RENAME COLUMN chosen_at TO turned_on_at;
COMMENT ON TABLE google_drive_copy IS
  'The Drive copy of call media: one row while it is on, naming the account that keeps new recordings; no row while it is off.';

-- The document refuses unknown fields, so the key is removed here.
UPDATE settings
SET document = document #- '{media,archive_enabled}',
    revision = revision + 1,
    updated_at = now()
WHERE (document -> 'media') ? 'archive_enabled';

ALTER TABLE google_account_grants
  ADD COLUMN scopes_source text NOT NULL DEFAULT 'google_reply'
    CHECK (scopes_source IN ('google_reply', 'assumed'));
-- A grant a sign-in on this build wrote is marked too; its one check at start costs a refresh.
UPDATE google_account_grants SET scopes_source = 'assumed';
ALTER TABLE google_account_grants ALTER COLUMN scopes_source DROP DEFAULT;

-- core's SourceConnection::Healthy as JSON, as `StoredConnection::new` writes it.
INSERT INTO source_connections (source_kind, account, state)
SELECT 'google-calendar',
       accounts.email,
       jsonb_build_object(
         'state', 'healthy',
         'since', to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"')
       )
FROM google_accounts AS accounts
WHERE NOT EXISTS (
  SELECT 1 FROM source_connections
  WHERE source_kind = 'google-calendar' AND account = accounts.email
);

-- A grant names the secret that holds its token, so it lives only while that secret does: a
-- settings write that drops the tokens (a new OAuth client) drops their grants here, and the
-- settings code knows nothing of the Google tables. A grant whose secret is gone serves nothing,
-- so it goes before the key is added. Deferred, so a sign-in may write the grant first.
DELETE FROM google_account_grants AS grants
WHERE NOT EXISTS (
  SELECT 1 FROM secrets
  WHERE secrets.kind = grants.token_kind AND secrets.subject = grants.email
);
ALTER TABLE google_account_grants
  ADD CONSTRAINT google_account_grants_token_secret
  FOREIGN KEY (token_kind, email) REFERENCES secrets (kind, subject)
  ON DELETE CASCADE
  DEFERRABLE INITIALLY DEFERRED;
