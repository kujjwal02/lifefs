-- Every state change of a backup run. A re-verification or a prune overwrites verified_at and
-- failure on the row; the earlier outcomes and their times stay readable here, their failure
-- texts do not. A first row has no from_state.
CREATE TABLE backup_run_transitions (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  backup_run_id uuid NOT NULL REFERENCES backup_runs (id),
  at timestamptz NOT NULL DEFAULT now(),
  from_state text CHECK (
    from_state IN ('running', 'created', 'verifying', 'verified', 'verify_failed', 'dump_failed',
                   'pruned')
  ),
  to_state text NOT NULL CHECK (
    to_state IN ('running', 'created', 'verifying', 'verified', 'verify_failed', 'dump_failed',
                 'pruned')
  ),
  cause text NOT NULL CHECK (
    cause IN ('started', 'dump_written', 'step_failed', 'verify_started', 'restore_checked',
              'pruned')
  )
);

CREATE INDEX backup_run_transitions_run ON backup_run_transitions (backup_run_id, id);
