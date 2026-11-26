-- Google revokes a grant, which is one account under one OAuth client, never one token alone. So
-- lifefs records whether meeting-capture holds a grant for an account under a client id, not where
-- each stored token came from. A row in `meeting_capture_grants` says meeting-capture signed in to
-- `email` with the OAuth client `client_id`. `lifefs import mc` adds one per account whose token it
-- imports, with mc's client id, and `lifefs sources sign-in --import-account` adds one with the
-- client id it ran with. A lifefs sign-in leaves the rows alone, so the fact survives a sign-in
-- again. The grant is shared while the stored client id equals the row's: a client change then
-- drops the account's token without a revoke at Google, and Remove warns that it ends
-- meeting-capture's access. Removing the account deletes its rows, since its revoke ends the grant.
--
-- The rows replace `secrets.token_origin`. Every token marked `imported` counts as shared under the
-- client id stored now, which keeps that column's safe side: the migration `token_origin` marked
-- every stored token `imported`, so none of them is revoked on a client change. A token whose
-- subject is no address, or a database with no client id, adds no row.
--
-- Manual reversal, for a downgrade to a build that writes `token_origin`:
--   ALTER TABLE secrets ADD COLUMN token_origin text CHECK (token_origin IN ('imported', 'signed_in'));
--   UPDATE secrets SET token_origin = 'imported'
--   WHERE kind IN ('google_refresh_token', 'drive_refresh_token');
--   ALTER TABLE secrets ADD CONSTRAINT secrets_token_origin_only_on_tokens
--   CHECK ((kind IN ('google_refresh_token', 'drive_refresh_token')) = (token_origin IS NOT NULL));
--   DROP TABLE meeting_capture_grants;
--   DELETE FROM _sqlx_migrations WHERE version = 20261205120000;

CREATE TABLE meeting_capture_grants (
  email text NOT NULL CHECK (strpos(email, '@') > 0),
  client_id text NOT NULL CHECK (client_id <> ''),
  recorded_at timestamptz NOT NULL DEFAULT now()
);
COMMENT ON TABLE meeting_capture_grants IS
  'meeting-capture holds a Google grant for email under the OAuth client client_id. Matched on lower(email).';
CREATE UNIQUE INDEX meeting_capture_grants_account_client
  ON meeting_capture_grants (lower(email), client_id);

INSERT INTO meeting_capture_grants (email, client_id)
SELECT DISTINCT ON (lower(secrets.subject)) secrets.subject, settings.document -> 'google' ->> 'client_id'
FROM secrets
CROSS JOIN settings
WHERE secrets.token_origin = 'imported'
  AND strpos(secrets.subject, '@') > 0
  AND coalesce(settings.document -> 'google' ->> 'client_id', '') <> ''
ORDER BY lower(secrets.subject), secrets.subject
ON CONFLICT DO NOTHING;

ALTER TABLE secrets DROP CONSTRAINT secrets_token_origin_only_on_tokens;
ALTER TABLE secrets DROP COLUMN token_origin;
