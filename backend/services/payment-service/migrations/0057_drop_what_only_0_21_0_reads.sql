SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    decided boolean := EXISTS (SELECT 1 FROM payout_stop) OR EXISTS (SELECT 1 FROM payout_effect_permit)
        OR EXISTS (SELECT 1 FROM payout_authority_change) OR EXISTS (SELECT 1 FROM payout);
BEGIN
    IF EXISTS (SELECT 1 FROM refund_line_authority WHERE mode <> 'LEDGER') THEN
        RAISE EXCEPTION 'REFUND_LINE_NOT_TURNED: this database was not turned to refunds whose side the ledger decides. Nothing was changed. Run payment-service 0.21.0 beside money-service 0.21.0 on it, turn it as https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/refund-line-by-ledger.md says, start 0.22.0, then start this release';
    END IF;
    IF EXISTS (SELECT 1 FROM payout_authority WHERE state = 'CUTOVER') THEN
        RAISE EXCEPTION 'HANDOVER_NOT_ENDED: the handover of the stops of the payouts to money-service did not end. Nothing was changed. Run payment-service 0.21.0 on this database, end the handover as https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md says, start 0.22.0, then start this release';
    END IF;
    IF decided AND EXISTS (SELECT 1 FROM payout_authority WHERE state = 'LEGACY') THEN
        RAISE EXCEPTION 'NOT_HANDED_OVER: the stops of the payouts in this database were not handed over to money-service. Nothing was changed. Run payment-service 0.21.0 on this database, end the handover as https://github.com/chrysaor/jaypay-rs/blob/v0.21.0/docs/runbooks/payout-authority-cutover.md says, start 0.22.0, then start this release';
    END IF;
END
$$;

DROP TRIGGER payment_takes_the_order_of_its_session ON payment;

DROP FUNCTION payment_takes_the_order_of_its_session();

DROP TABLE payout_handover_receipt;
