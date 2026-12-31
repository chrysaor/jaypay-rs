from dataclasses import dataclass

from rehearsal import guard

REQUESTER = "rehearsal_requester"
APPROVER = "rehearsal_approver"
ADMINISTRATOR = "jaypay"
REQUEST = "public.request_payout_batch_limit(text,text,bigint,bigint[],text,text)"
APPROVE = "public.approve_payout_batch_limit(text)"
TOTAL = 10_000_000
ONE_BATCH = 1_000_000
ABOVE_THE_TOTAL = "The largest batch of a merchant cannot be above a total limit"
SAME_PERSON = "A different person must approve the request"
REASON = "The rehearsal of the cutover approves the first limits of the batches"


@dataclass(frozen=True)
class Script:
    user: str
    sql: str
    refused: str = ""


def first(statements):
    return f"{guard.READS_THE_MOVED_CLOCK};\n{statements}"


def asked(key, scope, amounts):
    listed = ", ".join(str(amount) for amount in amounts)
    return first(f"SELECT public.request_payout_batch_limit('{key}', '{scope}', NULL, ARRAY[{listed}]::bigint[], "
                 f"'{REASON}', 'rehearsal-{key}');")


def approved(key):
    return first(f"SELECT public.approve_payout_batch_limit('{key}');")


def read(key):
    return first(f"SELECT 1 / count(*) FROM public.payout_batch_limit_request WHERE request_key = '{key}';")


def scripts(key):
    both = f"{REQUESTER}, {APPROVER}"
    return [
        Script(ADMINISTRATOR, first(
            f"CREATE ROLE {REQUESTER} LOGIN;\nCREATE ROLE {APPROVER} LOGIN;\n"
            f"GRANT CONNECT ON DATABASE money TO {both};\nGRANT USAGE ON SCHEMA public TO {both};\n"
            f"GRANT EXECUTE ON FUNCTION {REQUEST} TO {REQUESTER};\n"
            f"GRANT EXECUTE ON FUNCTION {APPROVE} TO {both};\n"
            f"GRANT SELECT ON public.payout_batch_limit_request TO {APPROVER};")),
        Script(REQUESTER, asked(f"{key}-early", "DEFAULT", [ONE_BATCH]), refused=ABOVE_THE_TOTAL),
        Script(REQUESTER, asked(f"{key}-total", "TOTAL", [TOTAL, TOTAL])),
        Script(REQUESTER, approved(f"{key}-total"), refused=SAME_PERSON),
        Script(APPROVER, read(f"{key}-total")),
        Script(APPROVER, approved(f"{key}-total")),
        Script(REQUESTER, asked(f"{key}-batch", "DEFAULT", [ONE_BATCH])),
        Script(APPROVER, read(f"{key}-batch")),
        Script(APPROVER, approved(f"{key}-batch")),
        Script(ADMINISTRATOR, first(
            f"REVOKE EXECUTE ON FUNCTION {REQUEST} FROM {REQUESTER};\n"
            f"REVOKE EXECUTE ON FUNCTION {APPROVE} FROM {both};\n"
            f"REVOKE SELECT ON public.payout_batch_limit_request FROM {APPROVER};\n"
            f"REVOKE USAGE ON SCHEMA public FROM {both};\nREVOKE CONNECT ON DATABASE money FROM {both};\n"
            f"ALTER ROLE {REQUESTER} NOLOGIN;\nALTER ROLE {APPROVER} NOLOGIN;")),
    ]


def approve(stack, key):
    for script in scripts(key):
        guard.reads_the_moved_clock_first(script.sql)
        answer = stack.sql("money", script.sql, user=script.user, fails=script.refused or None)
        if script.refused and answer is not None:
            raise SystemExit(f"rehearsal: FAILED: the database took what it has to refuse: {script.sql}")
