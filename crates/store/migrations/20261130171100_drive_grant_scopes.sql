-- The scopes Google granted at an account's Drive sign-in, as its token reply listed them. The
-- server reads them for the Drive stream access Settings shows: a grant without drive.readonly
-- cannot stream meeting-capture's uploads. A grant stored before this table, or imported from
-- meeting-capture, has no row, and Settings asks for a new sign-in.
CREATE TABLE drive_grant_scopes (
  account text PRIMARY KEY CHECK (account <> ''),
  scopes text[] NOT NULL,
  signed_in_at timestamptz NOT NULL DEFAULT now()
);
