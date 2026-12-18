ALTER TABLE ledger_reconciliation_run
    VALIDATE CONSTRAINT ledger_reconciliation_run_published_whole;
ALTER TABLE ledger_reconciliation_run
    VALIDATE CONSTRAINT ledger_reconciliation_run_of_a_whole_cutover;
ALTER TABLE payout_control_command
    VALIDATE CONSTRAINT payout_control_command_operation_check;
ALTER TABLE payout_control_command
    VALIDATE CONSTRAINT payout_control_command_source_only_of_an_import;
