-- The purge sweep covers call audio lines that arrive after a meeting's delete: lines received
-- after this time are not yet hidden or erased. NULL means no line was checked yet.
ALTER TABLE meeting_deletions ADD COLUMN late_lines_checked_at timestamptz;

-- Deletes made before the purge existed kept their content (decision 57). Each gets the full
-- undo window from now, the shown-to-hidden history row, and its hidden input observations.
-- The sweep adds their call audio lines, because late_lines_checked_at is NULL.
WITH earlier AS (
  SELECT d.meeting_id FROM meeting_deletions d
  WHERE NOT EXISTS (SELECT 1 FROM meeting_erasure_transitions t WHERE t.meeting_id = d.meeting_id)
),
moved AS (
  UPDATE meeting_deletions d
  SET purge_after = greatest(d.purge_after, now() + interval '30 days')
  FROM earlier WHERE d.meeting_id = earlier.meeting_id
  RETURNING d.meeting_id
)
INSERT INTO meeting_erasure_transitions (meeting_id, from_state, to_state)
SELECT meeting_id, 'shown', 'hidden' FROM moved;

INSERT INTO meeting_deletion_observations (meeting_id, observation_id)
SELECT DISTINCT d.meeting_id, input.id
FROM meeting_deletions d
JOIN meeting_inputs i ON i.meeting_id = d.meeting_id
CROSS JOIN LATERAL unnest(i.observation_ids) AS input (id)
ON CONFLICT DO NOTHING;
