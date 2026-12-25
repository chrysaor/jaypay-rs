SET LOCAL lock_timeout = '5s';

CREATE TABLE public.payout_limit_request (
    request_key text PRIMARY KEY CHECK (request_key COLLATE "C" ~ '^[A-Za-z0-9_.:-]{1,128}$'),
    merchant_id bigint NOT NULL CHECK (merchant_id > 0),
    reason text NOT NULL CHECK (char_length(reason) <= 1000 AND reason ~ '[^[:space:]]' AND reason !~ '[[:cntrl:]]'),
    reference text NOT NULL CHECK (char_length(reference) <= 200 AND reference ~ '[^[:space:]]' AND reference !~ '[[:cntrl:]]'),
    requested_by text NOT NULL,
    requester_oid oid NOT NULL,
    requested_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    incarnation uuid NOT NULL,
    revision bigint NOT NULL CHECK (revision > 0),
    round_id bigint NOT NULL CHECK (round_id > 0),
    base_version bigint NOT NULL CHECK (base_version >= 0),
    previous_global bigint[],
    previous_merchant bigint[],
    global_limits bigint[] NOT NULL CHECK (
        array_dims(global_limits) IS NOT DISTINCT FROM '[1:4]'
        AND array_position(global_limits, NULL) IS NULL AND 0 <= ALL(global_limits)
    ),
    merchant_limits bigint[] NOT NULL CHECK (
        array_dims(merchant_limits) IS NOT DISTINCT FROM '[1:4]'
        AND array_position(merchant_limits, NULL) IS NULL AND 0 <= ALL(merchant_limits)
    )
);

CREATE TABLE public.payout_limit_receipt (
    request_key text PRIMARY KEY REFERENCES public.payout_limit_request,
    version bigint NOT NULL UNIQUE CHECK (version > 0),
    approved_by text NOT NULL,
    approver_oid oid NOT NULL,
    approved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

REVOKE ALL ON public.payout_limit_request, public.payout_limit_receipt FROM PUBLIC, money_service;

CREATE FUNCTION public.keep_payout_limit_history() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
BEGIN
    RAISE EXCEPTION 'Payout limit history cannot be changed';
END;
$$;

REVOKE EXECUTE ON FUNCTION public.keep_payout_limit_history() FROM PUBLIC, money_service;

CREATE TRIGGER keep_payout_limit_request BEFORE UPDATE OR DELETE OR TRUNCATE ON public.payout_limit_request
    FOR EACH STATEMENT EXECUTE FUNCTION public.keep_payout_limit_history();

CREATE TRIGGER keep_payout_limit_receipt BEFORE UPDATE OR DELETE OR TRUNCATE ON public.payout_limit_receipt
    FOR EACH STATEMENT EXECUTE FUNCTION public.keep_payout_limit_history();

CREATE FUNCTION public.change_payout_limit(
    approving boolean, command_key text, merchant bigint, proposed_global bigint[], proposed_merchant bigint[],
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
    proposal public.payout_limit_request;
    receipt public.payout_limit_receipt;
    budget public.payout_budget_limit;
    current_version bigint;
    current_round bigint;
    old_global bigint[];
    old_merchant bigint[];
    has_merchants boolean := false;
    applied bigint;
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
    SELECT * INTO proposal FROM public.payout_limit_request WHERE request_key = command_key FOR UPDATE;
    IF approving THEN
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Unknown payout limit request';
        END IF;
        IF proposal.requested_by = session_user OR proposal.requester_oid = actor THEN
            RAISE EXCEPTION 'A different person must approve the request';
        END IF;
        SELECT * INTO receipt FROM public.payout_limit_receipt WHERE request_key = command_key;
        IF FOUND THEN
            IF receipt.approved_by <> session_user OR receipt.approver_oid <> actor THEN
                RAISE EXCEPTION 'Another person already approved this request';
            END IF;
            RETURN to_jsonb(proposal) || to_jsonb(receipt);
        END IF;
        merchant := proposal.merchant_id;
    ELSIF FOUND THEN
        IF (proposal.requested_by, proposal.requester_oid, proposal.merchant_id, proposal.global_limits,
            proposal.merchant_limits, proposal.reason, proposal.reference)
            IS DISTINCT FROM (session_user::text, actor, merchant, proposed_global, proposed_merchant, why, evidence) THEN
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

    SELECT coalesce(max(version), 0) INTO current_version FROM public.payout_limit_receipt;
    SELECT coalesce(max(payout_round_id), 1) INTO current_round FROM public.ledger_reconciliation_run
    WHERE observed_incarnation = control.incarnation;
    FOR budget IN
        SELECT * FROM public.payout_budget_limit WHERE currency = 'KRW'
        ORDER BY merchant_id NULLS FIRST FOR UPDATE
    LOOP
        IF budget.incarnation <> control.incarnation OR budget.round_id <> current_round THEN
            RAISE EXCEPTION 'Inconsistent payout limit incarnation or round';
        END IF;
        IF budget.merchant_id IS NULL THEN
            old_global := ARRAY[budget.round_count, budget.round_amount, budget.unresolved_count, budget.unresolved_amount];
        ELSE
            has_merchants := true;
            IF budget.merchant_id = merchant THEN
                old_merchant := ARRAY[budget.round_count, budget.round_amount, budget.unresolved_count, budget.unresolved_amount];
            END IF;
        END IF;
    END LOOP;
    IF old_global IS NULL AND NOT has_merchants THEN
        IF current_version <> 0 OR EXISTS (SELECT FROM public.payout_reservation)
            OR EXISTS (SELECT FROM public.ledger_reconciliation_run WHERE payout_round_id IS NOT NULL) THEN
            RAISE EXCEPTION 'Cannot restart payout limits with existing history';
        END IF;
    ELSIF old_global IS NULL OR NOT has_merchants THEN
        RAISE EXCEPTION 'Incomplete payout limits';
    END IF;

    IF NOT approving THEN
        INSERT INTO public.payout_limit_request (
            request_key, merchant_id, reason, reference, requested_by, requester_oid,
            incarnation, revision, round_id, base_version, previous_global, previous_merchant,
            global_limits, merchant_limits
        ) VALUES (
            command_key, merchant, why, evidence, session_user, actor,
            control.incarnation, control.revision, current_round, current_version, old_global, old_merchant,
            proposed_global, proposed_merchant
        ) RETURNING * INTO STRICT proposal;
        RETURN to_jsonb(proposal);
    END IF;

    IF (proposal.incarnation, proposal.revision, proposal.round_id, proposal.base_version,
        proposal.previous_global, proposal.previous_merchant)
        IS DISTINCT FROM (control.incarnation, control.revision, current_round, current_version, old_global, old_merchant) THEN
        RAISE EXCEPTION 'Stale payout limit request';
    END IF;

    INSERT INTO public.payout_budget_limit (
        incarnation, round_id, currency, merchant_id, round_count, round_amount, unresolved_count, unresolved_amount
    )
    SELECT control.incarnation, current_round, 'KRW', scope.id, limits[1], limits[2], limits[3], limits[4]
    FROM (VALUES (NULL::bigint, proposal.global_limits), (merchant, proposal.merchant_limits)) AS scope(id, limits)
    ORDER BY scope.id NULLS FIRST
    ON CONFLICT (currency, merchant_id) DO UPDATE SET
        round_count = excluded.round_count, round_amount = excluded.round_amount,
        unresolved_count = excluded.unresolved_count, unresolved_amount = excluded.unresolved_amount;
    GET DIAGNOSTICS applied = ROW_COUNT;
    IF applied <> 2 THEN
        RAISE EXCEPTION 'Both payout limits must be applied';
    END IF;

    INSERT INTO public.payout_limit_receipt (request_key, version, approved_by, approver_oid)
    VALUES (command_key, current_version + 1, session_user, actor) RETURNING * INTO STRICT receipt;
    RETURN to_jsonb(proposal) || to_jsonb(receipt);
END;
$$;

REVOKE EXECUTE ON FUNCTION public.change_payout_limit(boolean, text, bigint, bigint[], bigint[], text, text)
    FROM PUBLIC, money_service;

CREATE FUNCTION public.request_payout_limit(
    key text, merchant_id bigint, global_limits bigint[], merchant_limits bigint[], reason text, reference text
) RETURNS jsonb
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
RETURN public.change_payout_limit(false, key, merchant_id, global_limits, merchant_limits, reason, reference);

REVOKE EXECUTE ON FUNCTION public.request_payout_limit(text, bigint, bigint[], bigint[], text, text)
    FROM PUBLIC, money_service;

CREATE FUNCTION public.approve_payout_limit(key text) RETURNS jsonb
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, pg_temp
RETURN public.change_payout_limit(true, key, NULL, NULL, NULL, NULL, NULL);

REVOKE EXECUTE ON FUNCTION public.approve_payout_limit(text) FROM PUBLIC, money_service;
