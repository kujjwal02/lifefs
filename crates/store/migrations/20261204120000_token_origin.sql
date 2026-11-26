-- Each Google refresh token records where it came from: `imported` when `lifefs import mc` stored
-- meeting-capture's own token, `signed_in` when a lifefs sign-in stored it. meeting-capture holds
-- the same grant as an imported token, so a new OAuth client drops an imported token without a
-- revoke at Google. Other secret kinds have no origin.
--
-- Every stored token is backfilled as `imported`. The importer's rows cannot be told apart: the
-- import ledger keeps a keyed digest SQL cannot check, a sign-in overwrites the same
-- (kind, subject) row, and an import batch that rolled back keeps its secrets with no ledger row.
-- A token marked `imported` is only left at Google on a client change, which is the safe side.

ALTER TABLE secrets ADD COLUMN token_origin text CHECK (token_origin IN ('imported', 'signed_in'));

UPDATE secrets
SET token_origin = 'imported'
WHERE kind IN ('google_refresh_token', 'drive_refresh_token');

ALTER TABLE secrets
  ADD CONSTRAINT secrets_token_origin_only_on_tokens
  CHECK ((kind IN ('google_refresh_token', 'drive_refresh_token')) = (token_origin IS NOT NULL));
