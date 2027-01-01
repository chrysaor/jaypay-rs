SET LOCAL lock_timeout = '5s';

DO $$
DECLARE
    moved bigint;
BEGIN
    SELECT count(*) INTO moved FROM public.top_up_ledger_pass
    WHERE ended_at IS NULL AND moved_at <> coalesce(own_moved_at, started_at);
    IF moved > 0 THEN
        RAISE EXCEPTION 'TOP_UP_LEDGER_PASS_MOVED_BY_0_22_0: % pass of the top-ups against the ledger is open and was moved by 0.22.0, which this release no longer tells from its own. Nothing was changed. Start wallet-service 0.23.0 on it, which ends the pass INCOMPLETE the next time it takes it, see https://github.com/chrysaor/jaypay-rs/blob/v0.23.0/docs/flow-states.md', moved;
    END IF;
END;
$$;

UPDATE public.outlast_saga
SET state = jsonb_set(state, '{stage,Voiding}', '"BankAccountNotConfirmed"')
WHERE kind = 'top-up' AND state #>> '{stage,Voiding}' = 'NoBankAccount';

UPDATE public.outlast_saga
SET state = jsonb_set(state, '{stage,Failed}', '"BankAccountNotConfirmed"')
WHERE kind = 'top-up' AND state #>> '{stage,Failed}' = 'NoBankAccount';

UPDATE public.outlast_outbox
SET payload = jsonb_set(payload, '{failure}', '"BankAccountNotConfirmed"')
WHERE kind = 'ledger-step' AND payload ->> 'failure' = 'NoBankAccount';
