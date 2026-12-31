SET LOCAL lock_timeout = '5s';

INSERT INTO old_payout (
    payout_id, public_id, request_id, payment_id, attempt, merchant_id, amount, bank_name,
    bank_account_number, payout_status, requested_at, answered_at, refusal_code, refusal_message,
    unanswered_since, acknowledged_at, closed_without_the_bank, bank_answered_after_close_at,
    claim_booked_at)
SELECT payout.payout_id, payout.public_id, payout.request_id, payout_payment.payment_id,
       payout_payment.attempt, payout.merchant_id, payout.amount, payout.bank_name,
       payout.bank_account_number, payout.payout_status, payout.requested_at, payout.answered_at,
       payout.refusal_code, payout.refusal_message, payout.unanswered_since, payout.acknowledged_at,
       payout.closed_without_the_bank, payout.bank_answered_after_close_at, payout.claim_booked_at
  FROM payout
  LEFT JOIN payout_payment ON payout_payment.payout_id = payout.payout_id;
