# The release files of the Mac app. Nothing here runs without the owner: `publish` uploads.

# Create the self-signed release signing identity in the login keychain, once. Keep the .p12 it writes.
[macos]
signing-cert:
    mkdir -p ~/.tauri
    scripts/release/create-signing-cert.sh "${LIFEFS_SIGNING_IDENTITY:-lifefs Release}" ~/.tauri/lifefs-signing.p12

# Build the signed DMG, the signed updater package, latest.json and install.sh into <target>/dist.
[macos]
release-bundle:
    scripts/release/bundle.sh

# Check, then build the release files. Run `just signing-cert` once first.
[macos]
release: check release-bundle

# Check, build and publish the version's pushed tag from this Mac, without the Release workflow.
[macos]
publish:
    scripts/release/publish.sh check
    just release
    scripts/release/publish.sh upload

# Remove build output a build or a fresh clone can recreate. `--dry-run` lists it only.
clean *args:
    scripts/release/clean.sh {{ args }}
