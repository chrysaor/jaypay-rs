SET LOCAL lock_timeout = '5s';

UPDATE registered_bank_account SET linked_status_is_valid = false
WHERE linked_status_is_valid
  AND (bank_account_number = '123-333-9999'
       OR bank_name IS NULL OR bank_name !~ '[^[:space:]]'
       OR bank_account_number IS NULL OR bank_account_number !~ '[^[:space:]]');

INSERT INTO bank_account_change (change_id, membership_id, account_after, changed_by, reason_code, reason, service)
OVERRIDING SYSTEM VALUE
SELECT -max(account.registered_bank_account_id), account.membership_id, max(account.registered_bank_account_id), 'SYSTEM',
       'REGISTERED_BEFORE_THE_CHANGE_RECORDS',
       'Registered before the changes of an account were recorded, so the registration with the greatest id, which every lookup answered until now, is recorded as the current account',
       'banking-service'
FROM registered_bank_account account
WHERE account.membership_id IS NOT NULL
  AND NOT EXISTS (SELECT 1 FROM bank_account_change change
                  WHERE change.membership_id = account.membership_id)
GROUP BY account.membership_id;
