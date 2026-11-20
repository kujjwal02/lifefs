-- A backup run's state names the columns it fills. lifefs-backup parses a row into one enum
-- variant whose fields are these columns; the checks below keep every row parseable.
--
-- running        file_path (the planned dump file)
-- created        file_path, bytes, sha256, created_at
-- verifying      file_path, bytes, sha256, created_at
-- verified       file_path, bytes, sha256, created_at, verified_at
-- verify_failed  file_path, bytes, sha256, created_at, failure (verify may start again)
-- dump_failed    failure (final)
-- pruned         file_path, bytes, sha256, created_at, pruned_at (the file is deleted)

ALTER TABLE backup_runs DROP CONSTRAINT backup_runs_state_check;
ALTER TABLE backup_runs ADD COLUMN pruned_at timestamptz;

-- Rows before this migration had no planned file path while running, and one `failed` state
-- for both steps. A failed dump never stored a file path; a failed verification always did.
UPDATE backup_runs
SET state = 'dump_failed', file_path = NULL, bytes = NULL, sha256 = NULL, created_at = NULL,
    verified_at = NULL, failure = 'the run stopped before the dump finished'
WHERE state = 'running';

UPDATE backup_runs
SET state = 'dump_failed', bytes = NULL, sha256 = NULL, created_at = NULL, verified_at = NULL,
    failure = coalesce(failure, 'the dump failed')
WHERE state = 'failed' AND file_path IS NULL;

UPDATE backup_runs
SET state = 'verify_failed', verified_at = NULL,
    failure = coalesce(failure, 'the verification failed')
WHERE state = 'failed' AND file_path IS NOT NULL;

-- A re-verification kept the earlier verified_at beside verifying.
UPDATE backup_runs SET verified_at = NULL WHERE state IN ('created', 'verifying');
UPDATE backup_runs SET failure = NULL WHERE state IN ('created', 'verifying', 'verified');

ALTER TABLE backup_runs
  ADD CONSTRAINT backup_runs_state_check CHECK (
    state IN ('running', 'created', 'verifying', 'verified', 'verify_failed', 'dump_failed',
              'pruned')
  ),
  ADD CONSTRAINT backup_runs_sha256_hex CHECK (sha256 ~ '^[0-9a-f]{64}$'),
  ADD CONSTRAINT backup_runs_state_columns CHECK (
    CASE state
      WHEN 'running' THEN
        file_path IS NOT NULL AND bytes IS NULL AND sha256 IS NULL AND created_at IS NULL
        AND verified_at IS NULL AND pruned_at IS NULL AND failure IS NULL
      WHEN 'created' THEN
        file_path IS NOT NULL AND bytes IS NOT NULL AND sha256 IS NOT NULL
        AND created_at IS NOT NULL AND verified_at IS NULL AND pruned_at IS NULL
        AND failure IS NULL
      WHEN 'verifying' THEN
        file_path IS NOT NULL AND bytes IS NOT NULL AND sha256 IS NOT NULL
        AND created_at IS NOT NULL AND verified_at IS NULL AND pruned_at IS NULL
        AND failure IS NULL
      WHEN 'verified' THEN
        file_path IS NOT NULL AND bytes IS NOT NULL AND sha256 IS NOT NULL
        AND created_at IS NOT NULL AND verified_at IS NOT NULL AND pruned_at IS NULL
        AND failure IS NULL
      WHEN 'verify_failed' THEN
        file_path IS NOT NULL AND bytes IS NOT NULL AND sha256 IS NOT NULL
        AND created_at IS NOT NULL AND verified_at IS NULL AND pruned_at IS NULL
        AND failure IS NOT NULL
      WHEN 'dump_failed' THEN
        file_path IS NULL AND bytes IS NULL AND sha256 IS NULL AND created_at IS NULL
        AND verified_at IS NULL AND pruned_at IS NULL AND failure IS NOT NULL
      WHEN 'pruned' THEN
        file_path IS NOT NULL AND bytes IS NOT NULL AND sha256 IS NOT NULL
        AND created_at IS NOT NULL AND verified_at IS NULL AND pruned_at IS NOT NULL
        AND failure IS NULL
      ELSE false
    END
  );
