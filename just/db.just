# Dev database snapshots. See docs/live-testing-and-review.md.
# The database is the one `DATABASE_URL` names, or `lifefs` when it is unset.

snapshot_dir := justfile_directory() / ".scratch/db-snapshots"

# Save the dev database to `.scratch/db-snapshots/<name>.dump` in pg_dump custom format.
db-snapshot name:
    #!/usr/bin/env bash
    set -euo pipefail
    source "{{ justfile_directory() }}/just/db-common.sh"
    check_snapshot_name "{{ name }}"
    db=$(database_name)
    dump="{{ snapshot_dir }}/{{ name }}.dump"
    if [[ -e "$dump" ]]; then
      echo "snapshot '{{ name }}' exists, refusing to overwrite: $dump" >&2
      exit 1
    fi
    mkdir -p "{{ snapshot_dir }}"
    # A failed dump leaves no file that a later restore would trust.
    partial="$dump.partial"
    trap 'rm -f "$partial"' EXIT
    docker compose exec -T postgres pg_dump -U lifefs -Fc -d "$db" >"$partial"
    mv "$partial" "$dump"
    echo "snapshot '{{ name }}' of $db: $dump ($(du -h "$dump" | cut -f1))"

# Replace the dev database with a snapshot. Drops the database first, so tables added since go too.
db-restore name:
    #!/usr/bin/env bash
    set -euo pipefail
    source "{{ justfile_directory() }}/just/db-common.sh"
    check_snapshot_name "{{ name }}"
    db=$(database_name)
    dump="{{ snapshot_dir }}/{{ name }}.dump"
    if [[ ! -f "$dump" ]]; then
      echo "no snapshot '{{ name }}' at $dump; have: $(ls "{{ snapshot_dir }}" 2>/dev/null | sed 's/\.dump$//' | tr '\n' ' ')" >&2
      exit 1
    fi
    # --force ends open sessions, such as a running dev server.
    docker compose exec -T postgres dropdb -U lifefs --if-exists --force "$db"
    docker compose exec -T postgres createdb -U lifefs "$db"
    docker compose exec -T postgres pg_restore -U lifefs --no-owner --single-transaction --exit-on-error -d "$db" <"$dump"
    echo "restored '{{ name }}' into $db"

# List saved snapshots.
db-snapshots:
    @ls -lh "{{ snapshot_dir }}" 2>/dev/null || echo "no snapshots in {{ snapshot_dir }}"
