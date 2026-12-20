SET LOCAL lock_timeout = '5s';

UPDATE bank_balance_generation generation SET retired_at = obligation.created_at
FROM (SELECT generation_id, min(created_at) AS created_at FROM bank_balance_coverage_obligation
      WHERE reason = 'ABANDONED_HISTORY' GROUP BY generation_id) obligation
WHERE obligation.generation_id = generation.generation_id AND generation.retired_at IS NULL;
