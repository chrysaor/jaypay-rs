SET LOCAL lock_timeout = '5s';

DROP TRIGGER payout_attempt_is_kept ON payout_attempt;
DROP FUNCTION payout_attempt_is_kept();
