pub const COMPLETED_BY_THE_RELEASES_BEFORE: &str = "\
INSERT INTO bank_balance_comparison (day, outcome, attempts, cut_off, ledger_balance, \
  bank_balance, opening_balances, statement_differences, booked_after_the_cut_off, \
  payouts_in_flight, remittances_in_flight, top_ups_in_flight, unexplained, compared_at, \
  statement_revision, summed_until, openings_summed, remittances_summed, payouts_summed, \
  other_summed, recharges_held_summed, held_summed_by_suspense, built_on_comparison_id, \
  built_on_sums_state, built_on_verification_id) \
VALUES ($1, $2, 1, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), $13, $14, $15, $16, \
  $17, $18, $19, true, $20, $21, $22) \
ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
  attempts = bank_balance_comparison.attempts + 1, cut_off = EXCLUDED.cut_off, \
  ledger_balance = EXCLUDED.ledger_balance, bank_balance = EXCLUDED.bank_balance, \
  opening_balances = EXCLUDED.opening_balances, \
  statement_differences = EXCLUDED.statement_differences, \
  booked_after_the_cut_off = EXCLUDED.booked_after_the_cut_off, \
  payouts_in_flight = EXCLUDED.payouts_in_flight, \
  remittances_in_flight = EXCLUDED.remittances_in_flight, \
  top_ups_in_flight = EXCLUDED.top_ups_in_flight, unexplained = EXCLUDED.unexplained, \
  last_tried_at = now(), compared_at = now(), \
  statement_revision = EXCLUDED.statement_revision, \
  summed_until = EXCLUDED.summed_until, openings_summed = EXCLUDED.openings_summed, \
  remittances_summed = EXCLUDED.remittances_summed, \
  payouts_summed = EXCLUDED.payouts_summed, other_summed = EXCLUDED.other_summed, \
  recharges_held_summed = EXCLUDED.recharges_held_summed, \
  held_summed_by_suspense = EXCLUDED.held_summed_by_suspense, \
  built_on_comparison_id = EXCLUDED.built_on_comparison_id, \
  built_on_sums_state = EXCLUDED.built_on_sums_state, \
  built_on_verification_id = EXCLUDED.built_on_verification_id";

pub const NOT_READ_BY_THE_RELEASES_BEFORE: &str = "\
INSERT INTO bank_balance_comparison (day, outcome, attempts, built_on_comparison_id, \
  built_on_sums_state, built_on_verification_id) \
VALUES ($1, 'LEDGER_NOT_READ', 1, $2, $3, $4) \
ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
  attempts = bank_balance_comparison.attempts + 1, last_tried_at = now(), \
  built_on_comparison_id = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
    THEN bank_balance_comparison.built_on_comparison_id \
    ELSE EXCLUDED.built_on_comparison_id END, \
  built_on_sums_state = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
    THEN bank_balance_comparison.built_on_sums_state \
    ELSE EXCLUDED.built_on_sums_state END, \
  built_on_verification_id = CASE WHEN EXCLUDED.built_on_comparison_id IS NULL \
    THEN bank_balance_comparison.built_on_verification_id \
    ELSE EXCLUDED.built_on_verification_id END \
WHERE bank_balance_comparison.compared_at IS NULL";

pub const NOT_RECONCILED_BY_THE_RELEASES_BEFORE: &str = "\
INSERT INTO bank_balance_comparison (day, outcome, attempts) \
VALUES ($1, 'STATEMENT_NOT_RECONCILED', 1) \
ON CONFLICT (day) DO UPDATE SET outcome = EXCLUDED.outcome, \
  attempts = bank_balance_comparison.attempts + 1, last_tried_at = now() \
WHERE bank_balance_comparison.compared_at IS NULL";

pub const NOT_ANSWERED_BY_THE_RELEASES_BEFORE: &str = "\
UPDATE bank_balance_comparison SET outcome = 'BANKING_DID_NOT_ANSWER', \
  attempts = attempts + 1, last_tried_at = now() \
WHERE compared_at IS NULL";

pub const OBSERVED_BY_THE_RELEASE_BEFORE: &str = "\
INSERT INTO bank_balance_observation (day, mode, chain, observed_watermark, cut_off, \
  algorithm_version, compared, new_total, tail, reference, payouts_not_confirmed, \
  remittances_not_sent, remittances_not_confirmed, top_ups_not_credited, evidence, observed_at) \
VALUES ($1, 'LEGACY_WITH_SHADOW', 'ROOT', '700'::xid8, $2, 1, '{0,0,0,0,0}', \
  '{0,0,0,0,0,0,0}', '{0,0,0,0,0,0,0}', '{0,0,0,0,0,0,0}', 0, 0, 0, 0, 'BOTH_MATCH', now())";
