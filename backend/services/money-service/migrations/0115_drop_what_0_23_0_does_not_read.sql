SET LOCAL lock_timeout = '5s';

SELECT pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'));

DO $$
BEGIN
    IF NOT EXISTS (SELECT FROM public.top_up_retirement) THEN
        RAISE EXCEPTION 'OLD_TOP_UPS_NOT_RETIRED: the top-ups that money-service started in this database were not retired, so their tables were not dropped, see docs/runbooks/wallet-top-ups.md';
    END IF;
    IF EXISTS (SELECT FROM public.payout_budget_limit
               WHERE greatest(round_count, round_amount, unresolved_count, unresolved_amount) > 0) THEN
        RAISE EXCEPTION 'OLD_PAYOUT_LIMITS_ABOVE_ZERO: a limit of the payouts sent one by one is above zero, so the functions that lower it were not dropped, see docs/runbooks/payout-budget-limits.md';
    END IF;
END;
$$;

DROP FUNCTION public.approve_payout_limit(text);

DROP FUNCTION public.request_payout_limit(text, bigint, bigint[], bigint[], text, text);

DROP FUNCTION public.change_payout_limit(boolean, text, bigint, bigint[], bigint[], text, text);

DROP TABLE public.payout_limit_receipt, public.payout_limit_request;

DROP FUNCTION public.keep_payout_limit_history();

DROP TABLE
    public.single_payout_grant_closure,
    public.payout_handover,
    public.refund_line_authority,
    public.top_up_admission,
    public.wallet_recharged_set_aside;
