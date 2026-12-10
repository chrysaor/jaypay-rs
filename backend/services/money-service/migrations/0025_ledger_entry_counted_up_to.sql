ALTER TABLE ledger_entry
    ADD COLUMN counted_up_to bigint GENERATED ALWAYS AS (
        substring(entry_key FROM
            '^(?:payment-|payout:|confirmed:payout:|opening:payment:|refund:)([0-9]{1,18})(?:-decrease|:[0-9]{1,18})?$')::bigint
    ) STORED;
