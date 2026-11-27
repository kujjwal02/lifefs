# Install

lifefs for the Mac ships as a DMG for Apple silicon and macOS 15 or later. The app carries its own
server, Postgres with pgvector, the recorder, the job host and the Chrome extension. It needs no
Docker and no Homebrew Postgres.

No release exists yet. The release repository has no name, so `<owner>/<name>` stands for it below.

## Install a release

A self-signed release is not from an Apple developer account. A DMG that a browser downloaded
shows "Apple could not verify". Homebrew and the install script avoid that prompt.

### Homebrew

```sh
brew install --cask <owner>/tap/lifefs
```

The cask removes the quarantine flag after it installs the app.

### Install script

```sh
curl -fsSL https://github.com/<owner>/<name>/releases/latest/download/install.sh | sh
```

The script downloads the DMG, checks its SHA-256, quits a running copy, copies the app to
`/Applications` and opens it. `curl` sets no quarantine flag. To pick a release, set
`LIFEFS_VERSION=0.1.0` before `sh`.

### DMG by hand

1. Download `lifefs_<version>_aarch64.dmg` and its `.sha256` file from the release page.
2. Run `shasum -a 256 -c lifefs_<version>_aarch64.dmg.sha256` in the download folder.
3. Clear the quarantine flag on the DMG. The app copied out of it inherits the flag:
   `xattr -d com.apple.quarantine lifefs_<version>_aarch64.dmg`.
4. Open the DMG and drag lifefs to Applications.

## First-time setup

1. Open lifefs. It starts in the menu bar with no Dock icon and opens Settings on Setup.
2. Follow the Setup checklist: macOS permissions, speech models, a Google account and the AI runner.
3. Load the Chrome extension. In Settings, Recording, the Chrome extension row has "Show in
   Finder". In Chrome, open `chrome://extensions`, turn on Developer mode, choose Load unpacked
   and pick the folder Finder shows: `~/Library/Application Support/app.lifefs.desktop/extension`.

Load the extension once. The app copies the extension from its bundle into that folder at each
launch when the folder holds another version, and the extension reloads itself from the folder.

## Update

The app checks for an update every hour and downloads it in the background. The menu bar then
shows "Install update `<version>` and restart". The update also installs when you quit. It never
installs while a call is live.

Settings, General has "Check for updates" for a check on demand.

An extension from a build older than native protocol 9 cannot reload itself. After the first
update from such a build, open `chrome://extensions` and press the lifefs extension's reload
button once. Later updates reload it on their own.

Homebrew leaves the app alone, because the cask is marked as self-updating.
`brew upgrade --cask --greedy lifefs` forces it.

## Uninstall

1. Turn off "Open at login" in Settings, General.
2. Remove the extension in `chrome://extensions`. Delete `app.lifefs.host.json` from
   `~/Library/Application Support/Google/Chrome/NativeMessagingHosts/`, and from the same folder
   of each other Chromium browser.
3. Quit lifefs and delete `/Applications/lifefs.app`, or run `brew uninstall --cask lifefs`.
4. `~/Library/Application Support/app.lifefs.desktop` holds the database, the recordings, the
   settings and the logs. Delete it only to remove all of them. `brew uninstall --zap` leaves it.

## Make a release

Only the owner publishes. Every command runs at the repository root on an Apple silicon Mac.

### Once

1. Create the GitHub repository for the releases and the tap `<owner>/homebrew-tap`. Add the
   remote as `origin`.
2. Write the repository name into `release_repository` in `scripts/release/config.sh`. The updater
   address, `latest.json`, `install.sh` and the cask all come from that one name.
3. Run `just signing-cert`. It creates the "lifefs Release" identity and writes
   `~/.tauri/lifefs-signing.p12` and its password file. `LIFEFS_SIGNING_IDENTITY` names another
   certificate, such as a Developer ID.
4. Put the updater's private key at `~/.tauri/lifefs-updater.key` and its password in
   `~/.tauri/lifefs-updater.key.password`. The key must match `plugins.updater.pubkey` in
   `apps/desktop/src-tauri/tauri.conf.json`. If the private key is lost, run
   `cargo tauri signer generate -w ~/.tauri/lifefs-updater.key` and replace the public key.
5. For the Release workflow, add the repository secrets `APPLE_CERTIFICATE` (the `.p12`, base64),
   `APPLE_CERTIFICATE_PASSWORD`, `TAURI_SIGNING_PRIVATE_KEY`,
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` and `HOMEBREW_TAP_DEPLOY_KEY`.

Keep the `.p12`, the updater key and both passwords in a password manager. macOS ties the
permission grants to the signing identity. Installed apps reject every update that another updater
key signed.

### Each release

1. Set the version in `Cargo.toml` (`workspace.package.version`) and in
   `apps/desktop/src-tauri/tauri.conf.json`. Run `cargo update --workspace` and commit.
2. `just release` runs `just check` and then builds the release files into `<target>/dist`:
   the DMG and its `.sha256`, the updater package and its `.sig`, `latest.json` and `install.sh`.
3. Install the DMG on this Mac and run the live-test steps of the release handoff.
4. Push the commit to `main`, then `git tag v<version> && git push origin v<version>`.
5. The Release workflow builds and publishes on the pushed tag. It is the one publisher of a tag
   it runs on. Without a runner, cancel the queued run (`gh run cancel`) and run `just publish`:
   it refuses a tag the workflow runs or ran on, checks the tag, builds again, creates the GitHub
   release and points the cask at it.

`just release-bundle` builds without `just check`. `scripts/release/publish.sh cask` repeats the
cask step alone.

### What the bundle holds

| Path in `lifefs.app/Contents` | Built by |
|---|---|
| `MacOS/lifefs-desktop` | `cargo tauri build`. Chrome starts the same binary as the native messaging host |
| `MacOS/lifefs-server` | `stage-helpers.sh`. The binary holds the Postgres 17 archive (`postgresql_embedded`, `bundled`) |
| `MacOS/lifefs-jobs` | `stage-helpers.sh` |
| `MacOS/lifefs-capture` | `stage-helpers.sh` |
| `Frameworks/vector.dylib` | `stage-pgvector.sh`, against the same Postgres release |
| `Resources/pgvector/` | `stage-pgvector.sh`: `vector.control` and the SQL scripts |
| `Resources/notices/` | `stage-pgvector.sh` and the extension's licence file |
| `Resources/extension/` | `bun run build` in `apps/extension` |

`scripts/release/bundle.sh` stops when the built app lacks one of these files.

Speech models download from Settings and are not in the bundle. `claude` comes from the user's
login shell `PATH`.
