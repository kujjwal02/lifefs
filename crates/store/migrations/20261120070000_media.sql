-- One media record per call, derived from the call's media_finalized, media_archived and
-- media_purged observations and the purge job. `state` is core's CallMedia.
CREATE TABLE call_media (
  call_id uuid PRIMARY KEY REFERENCES calls (id) ON DELETE CASCADE,
  call_key text NOT NULL CHECK (call_key <> ''),
  -- The end of the capture's last sample: the `at` of the call's media lines.
  media_at timestamptz NOT NULL,
  state text NOT NULL CHECK (state IN
    ('stems', 'finalizing', 'finalized', 'archived', 'purged', 'finalize_failed')),
  manifest jsonb NOT NULL,
  -- Null until Drive holds a verified copy.
  drive_folder_id text,
  finalized_at timestamptz NOT NULL,
  archived_at timestamptz,
  -- When the purge job moved the record to `purged`.
  purge_marked_at timestamptz,
  -- When the desktop reported that it deleted the files.
  purged_at timestamptz,
  -- No record is purged without a verified archive.
  CHECK (state NOT IN ('archived', 'purged') OR (drive_folder_id IS NOT NULL AND archived_at IS NOT NULL)),
  CHECK (state = 'purged' OR (purge_marked_at IS NULL AND purged_at IS NULL)),
  CHECK (state <> 'purged' OR purge_marked_at IS NOT NULL)
);

CREATE INDEX call_media_by_key ON call_media (call_key, media_at DESC);
CREATE INDEX call_media_by_state ON call_media (state, media_at);

-- One row per backup run. `state` is the backup crate's BackupRun.
CREATE TABLE backup_runs (
  id uuid PRIMARY KEY,
  state text NOT NULL CHECK (state IN ('running', 'created', 'verifying', 'verified', 'failed')),
  file_path text,
  bytes bigint CHECK (bytes >= 0),
  sha256 text,
  started_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz,
  verified_at timestamptz,
  failure text
);
