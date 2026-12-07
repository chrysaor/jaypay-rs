ALTER TABLE member_account_action DROP CONSTRAINT member_account_action_action_check;
ALTER TABLE member_account_action ADD CONSTRAINT member_account_action_action_check
    CHECK (action IN ('CHECK', 'CHECK_AGAIN', 'SIGN_UP_AGAIN'));

ALTER TABLE member_account_action DROP CONSTRAINT member_account_action_outcome_check;
ALTER TABLE member_account_action ADD CONSTRAINT member_account_action_outcome_check
    CHECK (outcome IN ('ACCOUNT_CREATED', 'ACCOUNT_MISSING', 'NOT_ANSWERED', 'SIGN_UP_RESUMED', 'ACCOUNT_EXISTED'));

ALTER TABLE member_account_action DROP CONSTRAINT member_account_action_acted_by_check;
ALTER TABLE member_account_action ADD CONSTRAINT member_account_action_acted_by_check
    CHECK (acted_by IN ('STAFF', 'SYSTEM', 'MEMBER'));

ALTER TABLE member_account_action DROP CONSTRAINT member_account_action_names_who_acted;
ALTER TABLE member_account_action ADD CONSTRAINT member_account_action_names_who_acted CHECK (
    (acted_by = 'STAFF' AND staff IS NOT NULL) OR (acted_by IN ('SYSTEM', 'MEMBER') AND staff IS NULL)
);
