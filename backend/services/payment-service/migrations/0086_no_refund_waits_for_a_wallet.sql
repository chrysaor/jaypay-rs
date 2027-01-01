SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    waiting bigint;
BEGIN
    SELECT count(*) INTO waiting FROM public.refund WHERE refund_status = 'NO_WALLET_TO_RECEIVE';
    IF waiting > 0 THEN
        RAISE EXCEPTION 'REFUND_WAITS_FOR_A_WALLET: % refunds of this database wait in NO_WALLET_TO_RECEIVE, a state this release does not read. Nothing was changed. Start payment-service 0.23.0 on it and ask each again or close it from GET /settlement/refunds?status=NO_WALLET_TO_RECEIVE, see https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/runbooks/refund-controls.md', waiting;
    END IF;
END;
$$;
