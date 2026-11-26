-- Google accounts as one model (decision 109): any number of accounts, keyed by email, each with
-- its uses as switches, the scopes each stored refresh token holds, a calendar match order, and
-- one account, or none, that keeps recordings. The calendar accounts (settings
-- `google.accounts`), the Drive account (`drive.account`), the Drive grant scopes and the Drive
-- connection move here, and both keys leave the settings document.
--
-- Refresh tokens stay sealed in `secrets`: each seal binds its kind and account, so a row cannot
-- move to another kind. A grant row names the secret kind that holds its token.
-- `google_refresh_token` is the account's own token; a sign-in from the app or the CLI writes
-- it with every scope the account granted (Google's incremental consent). `drive_refresh_token`
-- is a Drive token from the old split Drive sign-in, kept so a migrated account keeps working;
-- the account's next sign-in replaces it.

CREATE TABLE google_accounts (
  -- As Google's userinfo sent it. Secrets of the account use the same spelling as subject.
  -- The check is loose so that no address the settings held stops the migration.
  email text PRIMARY KEY CHECK (strpos(email, '@') > 0),
  calendar_use text NOT NULL CHECK (calendar_use IN ('on', 'off')),
  drive_playback_use text NOT NULL CHECK (drive_playback_use IN ('on', 'off')),
  -- Calendar match order: on an equal match the lower position names the call.
  match_position integer NOT NULL CHECK (match_position > 0),
  added_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT google_accounts_match_position_key UNIQUE (match_position) DEFERRABLE INITIALLY IMMEDIATE
);
-- Google treats an address case-insensitively: the same address signed in again is one account.
CREATE UNIQUE INDEX google_accounts_email_lower_key ON google_accounts (lower(email));

CREATE TABLE google_account_grants (
  email text NOT NULL REFERENCES google_accounts (email) ON DELETE CASCADE,
  token_kind text NOT NULL CHECK (token_kind IN ('google_refresh_token', 'drive_refresh_token')),
  -- Every scope Google's token reply listed for the grant.
  scopes text[] NOT NULL,
  granted_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (email, token_kind)
);

-- No row: no account keeps recordings.
CREATE TABLE google_recordings_keeper (
  id smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
  email text NOT NULL REFERENCES google_accounts (email) ON DELETE CASCADE,
  chosen_at timestamptz NOT NULL DEFAULT now()
);

-- Each account's Drive sign-in state (decision 77), moved by every Drive token request for the
-- account. `state` is core's SourceConnection as JSON, tagged by "state".
CREATE TABLE google_drive_connections (
  email text PRIMARY KEY REFERENCES google_accounts (email) ON DELETE CASCADE,
  state jsonb NOT NULL
    CHECK (state ->> 'state' IN ('needs_auth', 'healthy', 'degraded', 'paused') AND state ? 'since'),
  updated_at timestamptz NOT NULL DEFAULT now()
);

-- Calendar accounts, in their tie-break order. The Drive account among them plays from Drive.
-- Google treats an address case-insensitively, so every match below on the settings' spelling
-- ignores case, and the stored row keeps the calendar spelling.
INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
SELECT listed.email,
       'on',
       CASE WHEN lower(listed.email) = lower(settings.document -> 'drive' ->> 'account') THEN 'on' ELSE 'off' END,
       listed.position
FROM settings,
     jsonb_array_elements_text(COALESCE(settings.document -> 'google' -> 'accounts', '[]'::jsonb))
       WITH ORDINALITY AS listed (email, position)
WHERE settings.id
ON CONFLICT ((lower(email))) DO NOTHING;

-- The Drive account when it is no calendar account: Drive only, last in the match order.
INSERT INTO google_accounts (email, calendar_use, drive_playback_use, match_position)
SELECT settings.document -> 'drive' ->> 'account',
       'off',
       'on',
       COALESCE((SELECT max(match_position) FROM google_accounts), 0) + 1
FROM settings
WHERE settings.id AND settings.document -> 'drive' ->> 'account' IS NOT NULL
ON CONFLICT ((lower(email))) DO NOTHING;

-- A calendar sign-in, from lifefs or meeting-capture, asked the calendar scope only.
INSERT INTO google_account_grants (email, token_kind, scopes)
SELECT accounts.email,
       'google_refresh_token',
       ARRAY['https://www.googleapis.com/auth/calendar.events.readonly']
FROM google_accounts AS accounts
JOIN secrets ON secrets.kind = 'google_refresh_token' AND secrets.subject = accounts.email;

-- A Drive sign-in recorded its scopes. One with no row (from before that table, or imported from
-- meeting-capture) asked `drive.file` only. Secrets and their scope rows use the account's
-- own spelling, so these joins match exactly.
INSERT INTO google_account_grants (email, token_kind, scopes)
SELECT accounts.email,
       'drive_refresh_token',
       COALESCE(drive_grant_scopes.scopes, ARRAY['https://www.googleapis.com/auth/drive.file'])
FROM google_accounts AS accounts
JOIN secrets ON secrets.kind = 'drive_refresh_token' AND secrets.subject = accounts.email
LEFT JOIN drive_grant_scopes ON drive_grant_scopes.account = accounts.email;

-- The Drive account kept recordings.
INSERT INTO google_recordings_keeper (id, email)
SELECT 1, accounts.email
FROM google_accounts AS accounts
JOIN settings
  ON settings.id AND lower(settings.document -> 'drive' ->> 'account') = lower(accounts.email);

INSERT INTO google_drive_connections (email, state, updated_at)
SELECT google_accounts.email, drive_connection.state, drive_connection.updated_at
FROM drive_connection
JOIN google_accounts ON lower(google_accounts.email) = lower(drive_connection.account)
ON CONFLICT (email) DO NOTHING;

DROP TABLE drive_connection;
DROP TABLE drive_grant_scopes;

-- The document refuses unknown fields, so both keys are removed here.
UPDATE settings
SET document = (document #- '{google,accounts}') #- '{drive,account}',
    revision = revision + 1,
    updated_at = now()
WHERE (document -> 'google') ? 'accounts' OR (document -> 'drive') ? 'account';
