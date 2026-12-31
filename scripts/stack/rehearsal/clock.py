from datetime import datetime, timedelta, timezone
from pathlib import Path

from rehearsal import guard

INSTALL = Path(__file__).resolve().parents[3] / "backend/services/banking-service/tests/support/moved_clock.sql"
DATABASES = {"banking": None, "money": "money_owner", "payment": None}
MOVED_BY = "SELECT extract(epoch FROM by) FROM public.moved_clock"
NONE_RECONCILES = ("BEGIN; LOCK TABLE ledger_reconciliation_run IN EXCLUSIVE MODE; "
                   "SELECT 1 / (count(*) = 0)::int FROM ledger_reconciliation_run WHERE outcome = 'RUNNING'; {move}; COMMIT")


def moved(current, to, now):
    by = to - now
    if by <= current:
        raise guard.Refused(f"the clock is moved by {current} and would go back to {by}, and it only goes forward")
    return by


def move_statement(by):
    amount = f"make_interval(secs => {by.total_seconds():.6f})"
    return f"UPDATE public.moved_clock SET by = {amount} WHERE by < {amount} RETURNING 1"


def install(stack):
    for database, owner in DATABASES.items():
        become = f"SET ROLE {owner};\n" if owner else ""
        stack.sql(database, become + INSTALL.read_text())


def shown(stack):
    by = timedelta(seconds=float(stack.sql("money", MOVED_BY)[0][0]))
    return by, datetime.now(timezone.utc) + by


def move(stack, to):
    current, _ = shown(stack)
    statement = move_statement(moved(current, to, datetime.now(timezone.utc)))
    for _ in range(600):
        if stack.sql("money", NONE_RECONCILES.format(move=statement), fails=True) is not None:
            break
        stack.sleep(0.1)
    else:
        raise SystemExit("rehearsal: FAILED: a reconciliation of the ledger always ran, so the clock was not moved")
    for database in ("banking", "payment"):
        if stack.sql(database, statement) != [["1"]]:
            raise SystemExit(f"rehearsal: FAILED: the clock of {database} was not moved forward")
