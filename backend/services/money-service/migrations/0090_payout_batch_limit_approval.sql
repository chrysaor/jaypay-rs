SET LOCAL lock_timeout = '5s';

CREATE TABLE public.payout_batch_limit_request (
    request_key text PRIMARY KEY CHECK (request_key COLLATE "C" ~ '^[A-Za-z0-9_.:-]{1,128}$'),
    scope text NOT NULL CHECK (scope IN ('TOTAL', 'DEFAULT', 'MERCHANT')),
    merchant_id bigint CHECK (merchant_id > 0),
    limits bigint[] NOT NULL CHECK (array_position(limits, NULL) IS NULL AND 0 <= ALL(limits)),
    reason text NOT NULL CHECK (char_length(reason) <= 1000 AND reason ~ '[^[:space:]]' AND reason !~ '[[:cntrl:]]'),
    reference text NOT NULL CHECK (char_length(reference) <= 200 AND reference ~ '[^[:space:]]' AND reference !~ '[[:cntrl:]]'),
    requested_by text NOT NULL,
    requester_oid oid NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    incarnation uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    round_id bigint NOT NULL CHECK (round_id > 0),
    base_version bigint NOT NULL CHECK (base_version >= 0),
    previous bigint[],
    CONSTRAINT payout_batch_limit_request_names_a_merchant_only_for_one
        CHECK ((scope = 'MERCHANT') = (merchant_id IS NOT NULL)),
    CONSTRAINT payout_batch_limit_request_has_the_amounts_of_its_scope
        CHECK (array_dims(limits) IS NOT DISTINCT FROM CASE scope WHEN 'TOTAL' THEN '[1:2]' ELSE '[1:1]' END)
);

CREATE TABLE public.payout_batch_limit_receipt (
    request_key text PRIMARY KEY REFERENCES public.payout_batch_limit_request,
    version bigint NOT NULL UNIQUE CHECK (version > 0),
    approved_by text NOT NULL,
    approver_oid oid NOT NULL,
    approved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

REVOKE ALL ON public.payout_batch_limit_request, public.payout_batch_limit_receipt FROM PUBLIC, money_service;

CREATE FUNCTION public.change_payout_batch_limit(
    approving boolean, command_key text, asked_scope text, merchant bigint, asked_limits bigint[],
    why text, evidence text
) RETURNS jsonb
LANGUAGE plpgsql
SET search_path = pg_catalog, pg_temp
SET timezone = 'UTC'
SET lock_timeout = '5s'
AS $$
DECLARE
    actor oid;
    control public.payout_control;
    proposal public.payout_batch_limit_request;
    receipt public.payout_batch_limit_receipt;
    usage public.payout_usage;
    current_version bigint;
    current_round bigint;
    old_limits bigint[];
BEGIN
    SELECT oid INTO actor FROM pg_roles
    WHERE rolname = session_user AND rolcanlogin AND NOT rolsuper AND NOT rolcreaterole
      AND rolname NOT IN ('jaypay', 'money_owner', 'money_service', 'money_migrator',
                          'clickhouse_money', 'clickhouse_payment', 'wallet');
    IF actor IS NULL THEN
        RAISE EXCEPTION 'A personal login is required' USING ERRCODE = '42501';
    END IF;
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Payout limit changes require READ COMMITTED';
    END IF;

    PERFORM pg_advisory_xact_lock(hashtext('payout-budget'), hashtext('KRW'));
    PERFORM pg_advisory_xact_lock_shared(hashtext('payout_control'));
    SELECT * INTO STRICT control FROM public.payout_control FOR SHARE;
    SELECT * INTO proposal FROM public.payout_batch_limit_request WHERE request_key = command_key FOR UPDATE;
    IF approving THEN
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Unknown payout limit request';
        END IF;
        IF proposal.requested_by = session_user OR proposal.requester_oid = actor THEN
            RAISE EXCEPTION 'A different person must approve the request';
        END IF;
        SELECT * INTO receipt FROM public.payout_batch_limit_receipt WHERE request_key = command_key;
        IF FOUND THEN
            IF receipt.approved_by <> session_user OR receipt.approver_oid <> actor THEN
                RAISE EXCEPTION 'Another person already approved this request';
            END IF;
            RETURN to_jsonb(proposal) || to_jsonb(receipt);
        END IF;
        asked_scope := proposal.scope;
        merchant := proposal.merchant_id;
        asked_limits := proposal.limits;
    ELSIF FOUND THEN
        IF (proposal.requested_by, proposal.requester_oid, proposal.scope, proposal.merchant_id,
            proposal.limits, proposal.reason, proposal.reference)
            IS DISTINCT FROM (session_user::text, actor, asked_scope, merchant, asked_limits, why, evidence) THEN
            RAISE EXCEPTION 'Conflicting payout limit request';
        END IF;
        RETURN to_jsonb(proposal);
    END IF;

    IF control.enforced_since IS NULL OR control.deciding_run_id IS NOT NULL OR NOT EXISTS (
        SELECT FROM public.payout_block
        WHERE scope = 'GLOBAL' AND cause = 'STAFF' AND closed_at IS NULL
    ) THEN
        RAISE EXCEPTION 'Payout limits require enforcement, a global staff stop and no deciding run';
    END IF;

    SELECT * INTO usage FROM public.payout_usage WHERE currency = 'KRW' FOR UPDATE;
    SELECT coalesce(max(version), 0) INTO current_version FROM public.payout_batch_limit_receipt;
    SELECT coalesce(max(payout_round_id), 1) INTO current_round FROM public.ledger_reconciliation_run
    WHERE observed_incarnation = control.incarnation;
    IF usage.currency IS NULL THEN
        IF current_version <> 0 OR EXISTS (SELECT FROM public.payout_batch_reservation) THEN
            RAISE EXCEPTION 'Cannot restart payout limits with existing history';
        END IF;
    ELSIF usage.incarnation <> control.incarnation OR usage.round_id <> current_round THEN
        RAISE EXCEPTION 'Inconsistent payout limit incarnation or round';
    END IF;

    IF 0 < ANY(asked_limits) AND (
        EXISTS (SELECT FROM public.payout_budget_limit
                WHERE greatest(round_count, round_amount, unresolved_count, unresolved_amount) > 0)
        OR EXISTS (SELECT FROM public.payout_reservation reserved
                   WHERE EXISTS (SELECT FROM public.payout_evidence_hold held
                                 WHERE held.payment_id = reserved.payment_id)
                      OR (NOT EXISTS (SELECT FROM public.payout_movement moved
                                      WHERE moved.payment_id = reserved.payment_id)
                          AND NOT EXISTS (SELECT FROM public.payout_cancellation cancelled
                                          WHERE cancelled.payment_id = reserved.payment_id)))
    ) THEN
        RAISE EXCEPTION 'The limits of payouts sent one by one are above zero or one of those payouts is unresolved';
    END IF;

    IF asked_scope = 'TOTAL' THEN
        SELECT ARRAY[round_amount, unresolved_amount] INTO old_limits
        FROM public.payout_total_limit WHERE currency = 'KRW';
        IF EXISTS (SELECT FROM public.payout_merchant_limit
                   WHERE maximum > least(asked_limits[1], asked_limits[2])) THEN
            RAISE EXCEPTION 'A total limit cannot be below the largest batch of a merchant';
        END IF;
    ELSE
        SELECT ARRAY[maximum] INTO old_limits FROM public.payout_merchant_limit
        WHERE currency = 'KRW' AND merchant_id IS NOT DISTINCT FROM merchant;
        IF asked_limits[1] > coalesce((SELECT least(round_amount, unresolved_amount)
                                       FROM public.payout_total_limit WHERE currency = 'KRW'), 0) THEN
            RAISE EXCEPTION 'The largest batch of a merchant cannot be above a total limit';
        END IF;
    END IF;

    IF NOT approving THEN
        INSERT INTO public.payout_batch_limit_request (
            request_key, scope, merchant_id, limits, reason, reference, requested_by, requester_oid,
            incarnation, revision, round_id, base_version, previous
        ) VALUES (
            command_key, asked_scope, merchant, asked_limits, why, evidence, session_user, actor,
            control.incarnation, control.revision, current_round, current_version, old_limits
        ) RETURNING * INTO STRICT proposal;
        RETURN to_jsonb(proposal);
    END IF;

    IF (proposal.incarnation, proposal.revision, proposal.round_id, proposal.base_version, proposal.previous)
        IS DISTINCT FROM (control.incarnation, control.revision, current_round, current_version, old_limits) THEN
        RAISE EXCEPTION 'Stale payout limit request';
    END IF;

    INSERT INTO public.payout_usage (currency, incarnation, round_id, round_amount, unresolved_amount)
    VALUES ('KRW', control.incarnation, current_round, 0, 0)
    ON CONFLICT (currency) DO NOTHING;
    IF asked_scope = 'TOTAL' THEN
        INSERT INTO public.payout_total_limit (currency, round_amount, unresolved_amount)
        VALUES ('KRW', asked_limits[1], asked_limits[2])
        ON CONFLICT (currency) DO UPDATE SET
            round_amount = excluded.round_amount, unresolved_amount = excluded.unresolved_amount;
    ELSE
        INSERT INTO public.payout_merchant_limit (currency, merchant_id, maximum)
        VALUES ('KRW', merchant, asked_limits[1])
        ON CONFLICT (currency, merchant_id) DO UPDATE SET maximum = excluded.maximum;
    END IF;

    INSERT INTO public.payout_batch_limit_receipt (request_key, version, approved_by, approver_oid)
    VALUES (command_key, current_version + 1, session_user, actor) RETURNING * INTO STRICT receipt;
    RETURN to_jsonb(proposal) || to_jsonb(receipt);
END;
$$;

REVOKE EXECUTE ON FUNCTION public.change_payout_batch_limit(boolean, text, text, bigint, bigint[], text, text)
    FROM PUBLIC, money_service;

CREATE FUNCTION public.request_payout_batch_limit(
    key text, scope text, merchant_id bigint, limits bigint[], reason text, reference text
) RETURNS jsonb
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
RETURN public.change_payout_batch_limit(false, key, scope, merchant_id, limits, reason, reference);

REVOKE EXECUTE ON FUNCTION public.request_payout_batch_limit(text, text, bigint, bigint[], text, text)
    FROM PUBLIC, money_service;

CREATE FUNCTION public.approve_payout_batch_limit(key text) RETURNS jsonb
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
RETURN public.change_payout_batch_limit(true, key, NULL, NULL, NULL, NULL, NULL);

REVOKE EXECUTE ON FUNCTION public.approve_payout_batch_limit(text) FROM PUBLIC, money_service;
