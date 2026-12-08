ALTER TABLE bank_account_change ADD COLUMN service_proof text;

ALTER TABLE bank_account_change ADD CONSTRAINT bank_account_change_says_how_the_service_was_known CHECK (
    service_proof IS NULL OR (changed_by = 'SYSTEM' AND service_proof IN ('PROVEN', 'DECLARED'))
);

ALTER TABLE bank_transfer_closing ADD COLUMN service_proof text;

ALTER TABLE bank_transfer_closing ADD CONSTRAINT bank_transfer_closing_says_how_the_service_was_known CHECK (
    service_proof IS NULL OR service_proof IN ('PROVEN', 'DECLARED')
);
