# Production readiness

lifefs may ship to the public later. Build every feature as if it ships now, so release needs no
rework. The review skill checks this list on every change.

## Install and update

- The Mac app ships as a signed and notarised DMG and a Homebrew cask. It needs an Apple Developer
  ID certificate. Self-signed builds are for development only.
- The Tauri updater checks a signed feed. It never installs during a recording.
- The server ships as one static binary and an OCI image, with a sample `compose.yaml` that runs it
  with Postgres.
- The desktop app can start and supervise a local server, so a user with no VPS installs one app.
- Migrations run on start, forward only, and refuse to run on a newer schema.

## First run

- Onboarding asks for each OS permission at the moment a feature needs it, with the reason in one
  sentence and a link to the System Settings pane.
- Every source connects from the UI. No step needs a terminal, a config file or an env var.
- Empty states say what will appear and how to make it appear.
- An unsigned-in source shows "Connect", never an error.

## No developer assumptions

- No hard-coded paths, names, email domains, time zones or account order. Each is a setting with a
  default derived from the OS.
- The vault path is a setting. The app works with no vault, storing notes in Postgres only.
- Paths come from the `directories` crate. Nothing assumes `/Users/<name>`.
- User-visible text lives in one message catalogue per app, ready for translation.
- Dates and times format with the user's locale and time zone.

## Accounts and API access

- OAuth clients belong to a lifefs project, not a personal one, before release.
- Gmail and Drive restricted scopes need Google verification and a yearly CASA security assessment
  for a public app. Prefer narrower scopes (`gmail.metadata`, `drive.file`) when they cover the
  feature. Each new scope is recorded in `docs/oauth-scopes.md` with its verification cost.
- Streaming an imported recording from Drive needs the restricted scope `drive.readonly`. Before a
  public release, pass Google's verification and the CASA security assessment for it (decision
  107). The first-run prompt for it is the Google Drive sign-in. To uninstall, the user revokes
  lifefs at `myaccount.google.com/connections`.
- Slack and Microsoft apps follow the same rule: smallest scopes, one table of what each enables.
- Bring-your-own-key works for every provider. Agent runners detect installed CLIs and say which
  are signed in.

## Data ownership

- Export: every user can export all data as JSON and markdown from the UI.
- Delete: a source disconnect offers to delete its observations and derived records.
- Uninstall: one menu item removes the LaunchAgent, native host manifests, the extension and,
  if asked, all data.
- Backups: scheduled, verified, restorable from the UI.

## Trust

- Telemetry and crash reports are opt-in at first run, with a page that lists every field sent.
- Recording shows a visible indicator. Consent text for meeting recording is shown before the first
  recording, with a per-contact "never record" list.
- A privacy page and a security page ship in the docs site.
- Licences of all dependencies and bundled models are listed in the app's About screen, generated
  from the same data as `generated/libraries.md`.

## Quality bar

- Every screen meets `docs/design.md` and passes `/impeccable audit`.
- Every control works from the keyboard. VoiceOver reads every control.
- Error messages say what happened and what the user can do. No raw error codes or stack traces in
  the UI; those go to telemetry with a reference id the user can copy.
- A semver version and a changelog entry for every release. API changes follow `/v1` versioning.
