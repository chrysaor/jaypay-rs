SET LOCAL lock_timeout = '5s';

SELECT certified_at FROM old_top_up_copy FOR UPDATE;

WITH certified AS (
    INSERT INTO handover_comparison (asked_by, ended_at)
    SELECT 'migration 0014', now()
    FROM old_top_up_copy copy
    WHERE copy.certified_at IS NULL
      AND copy.rounds = 0
      AND copy.rounds_started = 0
      AND copy.finished_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM top_up)
      AND NOT EXISTS (SELECT 1 FROM outlast_saga WHERE kind = 'top-up')
      AND NOT EXISTS (SELECT 1 FROM handover_comparison)
    RETURNING comparison_id
)
UPDATE old_top_up_copy
SET retirement_id = '00000000-0000-0000-0000-000000000000',
    certified_at = now(),
    final_comparison_id = certified.comparison_id,
    revision = revision + 1
FROM certified;
