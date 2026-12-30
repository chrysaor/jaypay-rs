import json
from concurrent.futures import ThreadPoolExecutor
from time import monotonic, sleep
from unittest import TestCase
from uuid import UUID


def exercise(db):
    check = TestCase()
    context = dict(repository="example/repo", approved="0.22.0", policy="v1", date="2026-12-28",
                   environments=["dev"], catalog=["t", "base"], release=["t"], dependencies=["base"], references={})
    expected = dict(daily=["t"], runtime=["t"])
    finding = ["t", "adv", "pkg"]
    metadata = dict(t=dict(db=dict(Version=2), created="2026-12-28T00:00:00Z", scanner="0.76.2"))
    report = dict(covered=["t"], findings=[finding], gaps=[], inventory=[], metadata=metadata, history_complete=True)

    def opening(batch, interval="1 hour"):
        return (f"SELECT open_intake(1,'{batch}','{json.dumps(context)}',"
                f"'{json.dumps(expected)}',clock_timestamp()+interval '{interval}')")

    def open_batch(batch):
        check.assertEqual(db(opening(batch)), "t")

    def submission(batch, source, snapshot=report, binding=context, epoch=1):
        snapshot = {"batch": batch, "source": source, "binding": binding, **snapshot}
        return f"SELECT ingest({epoch},'{batch}','{source}','{json.dumps(binding)}','{json.dumps(snapshot)}')"

    def ingest(*args, **kwargs):
        return db(submission(*args, **kwargs))

    def findings(batch):
        return json.loads(db(f"SELECT findings FROM intakes WHERE batch='{batch}'"))

    def claim(batch, category="release"):
        return db(f"SELECT claim(1,'{batch}','{category}')")

    def dispatch(attempt):
        return db(f"SELECT dispatch(1,'{UUID(attempt)}')")

    def expire(batch):
        return db(f"SELECT expire_intake(1,'{batch}')")

    open_batch("reverse")
    check.assertEqual(db("""SELECT plan(1,'reverse','["release"]',true)"""), "f")
    check.assertEqual(ingest("reverse", "daily", epoch=2), "")
    check.assertEqual(ingest("reverse", "runtime"), "collecting")
    check.assertEqual(ingest("reverse", "runtime"), "collecting")
    check.assertEqual(expire("reverse"), "collecting")
    check.assertEqual(claim("reverse"), "")
    check.assertEqual(claim("reverse", "health"), "")
    check.assertEqual(ingest("reverse", "daily"), "sealed")
    check.assertEqual(ingest("reverse", "runtime"), "sealed")
    check.assertEqual(findings("reverse"), [finding])
    issue = claim("reverse")
    check.assertEqual(dispatch(issue), "t")
    check.assertEqual(db(f"SELECT confirm(1,'{issue}','github','repo','issue-1')"), "t")
    alert = claim("reverse")
    check.assertEqual(ingest("reverse", "daily", dict(report, findings=[])), "held")
    check.assertEqual(findings("reverse"), [finding])
    check.assertEqual(dispatch(alert), "f")
    check.assertEqual(ingest("reverse", "daily"), "held")

    other = ["t", "new", "pkg"]
    open_batch("changed")
    check.assertEqual(ingest("changed", "daily"), "collecting")
    check.assertEqual(ingest("changed", "runtime"), "sealed")
    check.assertEqual(ingest("changed", "runtime", dict(report, findings=[other])), "held")
    check.assertCountEqual(findings("changed"), [finding, other])
    check.assertEqual(claim("changed"), "")

    for batch, changes in (("spoof", dict(source="daily")),
                           ("unbound", dict(binding=dict(context, policy="v2"))),
                           ("missing-metadata", dict(metadata={})),
                           ("dependency", dict(inventory=["base"])),
                           ("partial", dict(history_complete=False, inventory=["unlisted"]))):
        open_batch(batch)
        check.assertEqual(ingest(batch, "daily"), "collecting")
        check.assertEqual(ingest(batch, "runtime", dict(report, **changes)), "held")
        check.assertEqual(claim(batch), "")
        check.assertEqual(claim(batch, "inventory"), "")

    open_batch("copied")
    check.assertEqual(ingest("copied", "runtime"), "collecting")
    check.assertEqual(ingest("copied", "daily", dict(report, batch="reverse")), "held")
    open_batch("incomplete")
    check.assertEqual(ingest("incomplete", "runtime"), "collecting")
    check.assertEqual(ingest("incomplete", "daily", dict(report, history_complete=False)), "held")

    open_batch("stale")
    check.assertEqual(ingest("stale", "runtime"), "collecting")
    check.assertEqual(ingest("stale", "daily"), "sealed")
    check.assertEqual(ingest("stale", "runtime", dict(report, inventory=["unlisted"])), "held")
    check.assertEqual(claim("stale", "inventory"), "")
    check.assertEqual(claim("stale"), "")

    open_batch("missing")
    check.assertEqual(ingest("missing", "runtime"), "collecting")
    check.assertEqual(ingest("missing", "daily", dict(report, covered=[], findings=[], metadata={})), "held")
    check.assertEqual(findings("missing"), [finding])
    check.assertEqual(claim("missing"), "")

    open_batch("policy")
    check.assertEqual(ingest("policy", "daily"), "collecting")
    check.assertEqual(ingest("policy", "runtime", binding=dict(context, policy="v2")), "held")
    check.assertEqual(claim("policy"), "")

    check.assertEqual(db(opening("silent", "-1 second")), "t")
    check.assertEqual(expire("silent"), "held")
    check.assertEqual(ingest("silent", "daily"), "held")
    check.assertEqual(claim("silent"), "")
    check.assertEqual(claim("silent", "inventory"), "")

    lock = (f"BEGIN; {opening('late', '1 second')}; {submission('late', 'daily')}; "
            "SET LOCAL application_name='late-intake'; SELECT pg_sleep(1.5); COMMIT")
    with ThreadPoolExecutor(max_workers=3) as pool:
        holder = pool.submit(db, lock)
        timeout = monotonic() + 5
        while db("SELECT count(*) FROM pg_stat_activity WHERE application_name='late-intake' "
                 "AND wait_event='PgSleep'") != "1":
            check.assertFalse(holder.done())
            check.assertLess(monotonic(), timeout)
            sleep(0.02)
        late = pool.submit(ingest, "late", "runtime")
        expiry = pool.submit(expire, "late")
        check.assertEqual(holder.result().splitlines(), ["t", "collecting"])
        check.assertEqual(late.result(), "held")
        check.assertEqual(expiry.result(), "held")
    check.assertEqual(findings("late"), [finding])
    check.assertEqual(claim("late"), "")

    open_batch("signals")
    check.assertEqual(ingest("signals", "daily"), "collecting")
    gap = dict(report, findings=[], covered=[], metadata={}, gaps=["database"], inventory=["unlisted"])
    check.assertEqual(ingest("signals", "runtime", gap), "held")
    check.assertEqual(claim("signals"), "")
    inventory = claim("signals", "inventory")
    check.assertEqual(dispatch(inventory), "t")
    check.assertEqual(dispatch(claim("signals", "health")), "t")
    check.assertEqual(db("SELECT stop_episode(1,'inventory')"), "t")
    check.assertEqual(db(f"SELECT confirm(1,'{inventory}','github','repo','issue-2')"), "t")
    check.assertEqual(claim("signals", "inventory"), "")

    open_batch("closed")
    check.assertEqual(ingest("closed", "daily"), "collecting")
    check.assertEqual(ingest("closed", "runtime"), "sealed")
    pending = claim("closed")
    check.assertEqual(db("SELECT stop_episode(1,'release')"), "t")
    check.assertEqual(dispatch(pending), "f")
    check.assertEqual(ingest("closed", "runtime"), "sealed")
    check.assertEqual(claim("closed"), "")
    open_batch("after")
    check.assertEqual(ingest("after", "daily"), "collecting")
    check.assertEqual(ingest("after", "runtime"), "sealed")
    check.assertEqual(claim("after"), "")
