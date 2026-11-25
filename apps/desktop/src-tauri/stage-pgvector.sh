#!/usr/bin/env bash
# Builds pgvector against the Postgres release that `lifefs-server` bundles, for the app's own
# database. The output goes to `pgvector/`: Tauri signs `vector.dylib` as a framework and copies
# `sql/` into `Contents/Resources/pgvector` and `notices/` into `Contents/Resources/notices`. `stage-helpers.sh` runs it.
#
# The Postgres release comes from `POSTGRESQL_VERSION` in `.cargo/config.toml`, the pin the server
# build uses. Its archive is the one `postgresql_embedded` caches in ~/.theseus/postgresql, or a
# download from the same release when missing. Either is checked against the SHA-256 pinned below,
# so a changed release asset fails the build instead of being trusted.
set -euo pipefail

pgvector_tag="v0.8.7"
pgvector_sha256="cac0b10c360f05b2d521200105ba3697e773d4cd3731f5a915a7e37ebe0bea85"

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
host="$(rustc -vV | awk '/^host:/ {print $2}')"
triple="${TAURI_ENV_TARGET_TRIPLE:-$host}"
if [ "$triple" != "$host" ]; then
  echo "stage-pgvector.sh builds for this Mac only ($host), got $triple" >&2
  exit 2
fi
pg_version="$(sed -n 's/^POSTGRESQL_VERSION = "=\([0-9.]*\)"$/\1/p' "$root/.cargo/config.toml")"
if [ -z "$pg_version" ]; then
  echo "stage-pgvector.sh: no POSTGRESQL_VERSION = \"=x.y.z\" in .cargo/config.toml" >&2
  exit 2
fi
out="$here/pgvector"
stamp="postgres $pg_version, pgvector $pgvector_tag, $triple"
if [ -f "$out/stamp" ] && [ "$(<"$out/stamp")" = "$stamp" ] && [ -f "$out/vector.dylib" ] \
  && [ -f "$out/sql/vector.control" ] && [ -f "$out/notices/pgvector-LICENSE" ]; then
  exit 0
fi

target_dir="$(cargo metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" | jq -r .target_directory)"
work="$target_dir/pgvector-build"
rm -rf "$work"
mkdir -p "$work"

archive_name="postgresql-$pg_version-$triple.tar.gz"
case "$pg_version-$triple" in
  17.12.0-aarch64-apple-darwin) expected="2f752033b208f9a6a12ef64a9ee23bf19149cff160841980db1e221bf7d24809" ;;
  *)
    echo "stage-pgvector.sh: no pinned SHA-256 for $archive_name; add it to the case above" >&2
    exit 2
    ;;
esac
archive="$HOME/.theseus/postgresql/$archive_name"
release="https://github.com/theseus-rs/postgresql-binaries/releases/download/$pg_version"
candidate="$archive"
if [ ! -f "$archive" ]; then
  candidate="$work/$archive_name"
  curl --fail --silent --show-error --location "$release/$archive_name" -o "$candidate"
fi
# Checked every time: the cache is shared with `postgresql_embedded` and anything else that
# writes it. A download enters the cache only once it matches.
actual="$(shasum -a 256 "$candidate" | awk '{print $1}')"
if [ "$expected" != "$actual" ]; then
  echo "stage-pgvector.sh: $candidate has SHA-256 $actual, expected $expected" >&2
  exit 1
fi
if [ "$candidate" != "$archive" ]; then
  mkdir -p "$(dirname "$archive")"
  mv "$candidate" "$archive"
fi
mkdir -p "$work/postgres"
tar -xzf "$archive" -C "$work/postgres" --strip-components 1

curl --fail --silent --show-error --location \
  "https://github.com/pgvector/pgvector/archive/refs/tags/$pgvector_tag.tar.gz" -o "$work/pgvector.tar.gz"
actual="$(shasum -a 256 "$work/pgvector.tar.gz" | awk '{print $1}')"
if [ "$actual" != "$pgvector_sha256" ]; then
  echo "stage-pgvector.sh: pgvector $pgvector_tag has SHA-256 $actual, expected $pgvector_sha256" >&2
  exit 1
fi
mkdir -p "$work/pgvector"
tar -xzf "$work/pgvector.tar.gz" -C "$work/pgvector" --strip-components 1

# The release was built on a CI Mac: its pgxs names that Mac's SDK and an LLVM for bitcode. This
# Mac's SDK replaces the first, and no bitcode is built. Postgres itself needs macOS 15.0.
(
  cd "$work/pgvector"
  MACOSX_DEPLOYMENT_TARGET=15.0 make --silent --jobs "$(sysctl -n hw.ncpu)" \
    PG_CONFIG="$work/postgres/bin/pg_config" PG_SYSROOT="$(xcrun --show-sdk-path)" with_llvm=no
)

rm -rf "$out"
mkdir -p "$out/sql"
cp "$work/pgvector/vector.dylib" "$out/"
cp "$work/pgvector/vector.control" "$work/pgvector/sql/"vector--*.sql "$out/sql/"
# The app ships both programs, so it ships their licences and the notices of the libraries the
# Postgres release links.
mkdir -p "$out/notices/postgresql"
cp "$work/pgvector/LICENSE" "$out/notices/pgvector-LICENSE"
cp "$work/postgres/COPYRIGHT" "$work/postgres/LICENSE" "$out/notices/postgresql/"
cp -R "$work/postgres/dependency-notices" "$out/notices/postgresql/"
# The release ships some notices read-only. The bundler clears extended attributes on every file
# in the app with `xattr -cr`, which fails on a file the owner cannot write.
chmod -R u+w "$out"
printf '%s\n' "$stamp" >"$out/stamp"
echo "pgvector $pgvector_tag for Postgres $pg_version: $out"
