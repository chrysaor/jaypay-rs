SET LOCAL lock_timeout = '5s';

GRANT SELECT ON ledger_entry, ledger_line TO money_service;
GRANT INSERT (entry_key, recorded_at) ON ledger_entry TO money_service;
GRANT INSERT (entry_key, account_type, account_owner, amount) ON ledger_line TO money_service;

GRANT SELECT, INSERT ON
    account_balance_recount,
    approval_decision,
    bank_balance_accepted_basis,
    bank_balance_checkpoint_candidate,
    bank_balance_checkpoint_repair_read,
    bank_balance_checkpoint_replacement,
    bank_balance_checkpoint_restart,
    bank_balance_comparison_revision,
    bank_balance_difference_change,
    bank_balance_integrity_event,
    bank_balance_integrity_event_batch,
    bank_balance_integrity_finding,
    bank_balance_late_entry_check,
    bank_balance_observation,
    bank_balance_sum_verification,
    ledger_adjustment,
    ledger_adjustment_request,
    ledger_fact,
    ledger_reconciliation_finding,
    ledger_reconciliation_merchant_difference,
    ledger_reconciliation_total,
    ledger_top_up_opened,
    outlast_event,
    payment_refund,
    payout_block_event,
    payout_control_activation,
    payout_obligation,
    review_action,
    staff_alone_action,
    top_up_retirement,
    wallet_reserved_recount
TO money_service;

GRANT SELECT, INSERT ON bank_balance_checkpoint TO money_service;
GRANT UPDATE (row_lock_permit) ON bank_balance_checkpoint TO money_service;

GRANT SELECT, INSERT, UPDATE ON
    account_balance,
    bank_balance_checkpoint_repair,
    bank_balance_checkpoint_request,
    bank_balance_checkpoint_verification,
    bank_balance_comparison,
    bank_balance_coverage_obligation,
    bank_balance_difference,
    bank_balance_generation,
    bank_balance_recount_work,
    bank_balance_revision_work,
    bank_claim,
    entry_not_posted,
    ledger_command,
    ledger_hold,
    ledger_reconciliation_run,
    payout_block,
    payout_control_command,
    wallet,
    wallet_change,
    wallet_recharged_set_aside
TO money_service;

GRANT SELECT, UPDATE ON
    bank_balance_checkpoint_state,
    payout_control,
    refund_line_authority,
    top_up_admission
TO money_service;

GRANT SELECT ON approval_request TO money_service;
GRANT INSERT (action, subject, amount, needed, why, requested_by, reason_code, reason, reference, detail, status)
    ON approval_request TO money_service;
GRANT UPDATE (status, approved_at, ended_at, outcome) ON approval_request TO money_service;

GRANT SELECT, INSERT, UPDATE, DELETE ON
    outlast_deadline,
    outlast_inbox,
    outlast_outbox,
    outlast_projection,
    outlast_saga,
    payout_obligation_unproven,
    refund_line_unproven
TO money_service;

GRANT SELECT ON bank_balance_checkpoint_activation, _sqlx_migrations TO money_service;
