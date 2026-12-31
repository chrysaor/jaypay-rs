SELECT (SELECT count(*) FROM payout WHERE payout_status = $1) + (SELECT count(*) FROM payout_batch WHERE coalesce(outcome, 'OPEN') = $2) AS found
