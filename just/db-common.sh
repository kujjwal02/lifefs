# Sourced by the db recipes in db.just.

# The name becomes a file name, so it is one plain path segment.
check_snapshot_name() {
  if [[ ! "$1" =~ ^[a-z0-9][a-z0-9_-]*$ ]]; then
    echo "name must match [a-z0-9][a-z0-9_-]*, got '$1'" >&2
    exit 2
  fi
}

# The last path segment of DATABASE_URL, without its query string.
database_name() {
  local url="${DATABASE_URL:-postgres://lifefs@127.0.0.1:54329/lifefs}"
  local db="${url##*/}"
  db="${db%%\?*}"
  if [[ ! "$db" =~ ^[a-z0-9_]+$ ]]; then
    echo "DATABASE_URL must end in a database name matching [a-z0-9_]+, got '$db'" >&2
    exit 2
  fi
  echo "$db"
}
