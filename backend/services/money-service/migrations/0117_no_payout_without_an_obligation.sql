SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    without bigint;
BEGIN
    SELECT count(*) INTO without FROM public.ledger_entry entry
    WHERE entry.entry_key LIKE 'payout:%'
      AND (NOT EXISTS (SELECT FROM public.payout_obligation obligation
                       WHERE obligation.entry_key = entry.entry_key)
           OR EXISTS (SELECT FROM public.payout_obligation_unproven unproven
                      WHERE unproven.entry_key = entry.entry_key));
    IF without > 0 THEN
        RAISE EXCEPTION 'OLD_PAYOUT_WITHOUT_AN_OBLIGATION: % payouts of this database were recorded before the obligations and have none, and this release does not prove one. Nothing was changed. Start money-service 0.23.0 on it, which proves them, and look at those it keeps apart, see https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/payout-obligation-unproven.md', without;
    END IF;
END;
$$;

ALTER TABLE public.refund_line_unproven DROP CONSTRAINT refund_line_unproven_reason_check;

ALTER TABLE public.refund_line_unproven ADD CONSTRAINT refund_line_unproven_reason_check CHECK (reason IN (
    'KEY_NOT_OF_A_PAYMENT', 'NO_DEBIT_UNDER_THE_PAYMENT', 'DEBIT_DOES_NOT_BACK_THE_PAYOUT',
    'COMMAND_RECORDED_OTHERWISE', 'DEBIT_OF_ANOTHER_OBLIGATION', 'ENTRY_NOT_A_PAYOUT',
    'PAYOUT_WITHOUT_AN_OBLIGATION'
));
