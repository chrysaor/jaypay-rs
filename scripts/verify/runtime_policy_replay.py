"""Private PostgreSQL rehearsal with a trusted clock, immutable scan slots and no network delivery."""

from concurrent.futures import ThreadPoolExecutor
from datetime import date, timedelta
import json
from pathlib import Path
from time import monotonic, sleep
from unittest import TestCase
from uuid import UUID

from runtime_intake import revision
from runtime_intake_replay import literal
from runtime_inventory import INVALID, require
from runtime_multi_replay import exercise
from runtime_notice_recovery import Provider
from runtime_policy import evaluate
from runtime_shared import options


def start(db, now, text):
    if db("SELECT to_regclass('policy_clock') IS NULL") == "t":
        db(Path(__file__).with_name("runtime_policy.sql").read_text())
    db(f"""INSERT INTO policy_clock(scope, batch, observed, policy, granted)
        SELECT (context->'scope') - 'run', batch, '{now.isoformat()}', {literal(text)}::jsonb #>> '{{}}', true
        FROM intakes WHERE batch = 'lab'""")


def update(now, batch, text, granted):
    require(batch.isascii() and batch.isalnum())
    return f"""WITH updated AS (
        UPDATE policy_clock SET observed = '{now.isoformat()}', batch = '{batch}',
            policy = {literal(text)}::jsonb #>> '{{}}', granted = {str(granted is True).lower()},
            version = version + 1
        WHERE lock_authority(1) AND observed <= '{now.isoformat()}'
        RETURNING version)
        SELECT count(*) FROM updated"""


def change(db, now, batch, text, granted=True):
    require(db(update(now, batch, text, granted)) == "1")


def race_change(db, now, batch, text):
    before = candidate(db)
    holder = f"""BEGIN;
        {update(now, batch, text, True)};
        SET LOCAL application_name='policy-clock';
        SET LOCAL statement_timeout='10s';
        DO $$
        BEGIN
            LOOP
                PERFORM pg_stat_clear_snapshot();
                EXIT WHEN EXISTS (
                    SELECT FROM pg_stat_activity WHERE datname=current_database()
                    AND pg_backend_pid()=ANY(pg_blocking_pids(pid))
                );
                PERFORM pg_sleep(0.02);
            END LOOP;
        END;
        $$;
        COMMIT;"""
    with ThreadPoolExecutor(1) as pool:
        writer = pool.submit(db, holder)
        timeout = monotonic() + 10
        while db("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() "
                 "AND application_name='policy-clock'") != "1":
            require(not writer.done() and monotonic() < timeout)
            sleep(0.02)
        require(db(before) == "retry")
        require(writer.result() == "1")


def candidate(db):
    data = json.loads(db("SELECT policy_input()"))
    try:
        result = evaluate(data["parts"], data["policy"], date.fromisoformat(data["day"]), data)
    except INVALID:
        result = None
    return f"SELECT apply_policy({literal(data)}, {literal(result)})"


def tick(db):
    for _ in range(3):
        state = db(candidate(db))
        if state != "retry":
            return state
    return "retry"


def pending(db):
    return json.loads(db("""
        SELECT coalesce(jsonb_agg(batch ORDER BY batch), '[]')
        FROM policy_changes WHERE remaining <> '[]' AND eligible(batch, category)
    """))


def send(db, provider, batch, lose_reply=False):
    key = UUID(batch)
    db(f"SELECT claim(1,batch,category) FROM policy_changes WHERE batch='{key}'")
    row = db(f"""SELECT jsonb_build_array(id,destination,state) FROM attempts
        WHERE batch='{key}' AND state IN ('reserved','dispatching')""")
    if not row:
        return
    attempt, destination, state = json.loads(row)
    if state == "reserved":
        if db(f"SELECT dispatch(1,'{attempt}')") != "t":
            return
        provider.send(1, attempt, destination)
        if lose_reply:
            return
    for epoch, original, dest, receipt in list(provider.effects):
        if (epoch, original, dest) == (1, attempt, destination):
            require(provider.confirm(db, epoch, original, dest, receipt))
            return


def drain(db, provider):
    unresolved = json.loads(db("""
        SELECT coalesce(jsonb_agg(id), '[]') FROM attempts JOIN policy_changes USING (batch)
        WHERE state = 'dispatching'
    """))
    for epoch, attempt, destination, receipt in list(provider.effects):
        if attempt in unresolved:
            require(provider.confirm(db, epoch, attempt, destination, receipt))
    for _ in range(3):
        for batch in pending(db):
            send(db, provider, batch)


def offline(db, now):
    text = Path("image-exceptions.json").read_text()
    start(db, now, text)
    data = json.loads(db("SELECT policy_input()"))
    result = evaluate(data["parts"], text, now.date())
    require(result["blocked"] and not result["unused"])
    entries = []
    for target, advisory, package in result["blocked"]:
        repo = target.partition("@")[0]
        entries.append(dict(image=repo, severity="CRITICAL", reason="Private trial",
                            issue="https://github.com/chrysaor/jaypay-rs/issues/1021",
                            expires=now.date().isoformat(), findings=[dict(id=advisory, package=package)]))
    controlled = json.dumps(dict(exceptions=entries))
    change(db, now, "lab", controlled)
    require(tick(db) == "evaluated" and not pending(db))
    change(db, now, "lab", text)
    with ThreadPoolExecutor(2) as pool:
        require(list(pool.map(tick, (db, db))) == ["evaluated", "evaluated"])
    provider = Provider()
    batch, = pending(db)
    send(db, provider, batch, lose_reply=True)
    drain(db, provider)
    require([row[2] for row in provider.effects] == ["repo", "alerts"])
    require(tick(db) == "evaluated")
    drain(db, provider)
    require(len(provider.effects) == 2)
    return dict(blocked=len(result["blocked"]), zero=len(result["zero"]), effects=len(provider.effects))


def fresh(db, batch, now, *, release=False, fault=None):
    from runtime_multi import check_report, plan_target
    from runtime_release_fixture import approved_proof
    from test_runtime_multi import sample

    scope, initial, reference, observed, ledger, marker, plans, reports, receipts, _ = sample()
    scope["run"] = marker[-1] = reference[-1]["nonce"] = observed[-1]["nonce"] = batch
    for key, plan in plans.items():
        plan.update(batch=batch, scope=revision(scope), repo="registry.invalid/images/" + key.lower(),
                    starts=now.isoformat(), deadline=(now + timedelta(hours=2)).isoformat(),
                    db=dict(Version=2, UpdatedAt=now.isoformat(), NextUpdate=(now + timedelta(hours=1)).isoformat()))
        if release and key == "A":
            plan["repo"] = "ghcr.io/chrysaor/jaypay-rs-payment-service"
        plan["profile"] = "sha256:" + revision(options("os")[:-1] + [plan["repo"] + "@" + plan["child"]])
    for row in ledger + [item for trace in (reference, observed) for event in trace for item in event["instances"]]:
        row[5] = plans["C" if row[0] == "c" else "A"]["repo"]
    for name, report in reports.items():
        plan = plans[name.split(":")[1]]
        report.update(ArtifactName=plan["repo"] + "@" + plan["child"], CreatedAt=now.isoformat())
        report["Metadata"]["RepoDigests"] = [report["ArtifactName"]]
        receipts[name].update(inputs=revision(plan), report=revision(report))
    if batch == "lab":
        for schema in ("runtime_coverage", "runtime_multi", "runtime_policy"):
            db(Path(__file__).with_name(schema + ".sql").read_text())
    releases, proofs = [], {}
    if release:
        target = plan_target(plans["A"])
        part = check_report(plans["A"], "daily", reports["daily:A"], receipts["daily:A"], now)
        releases.append(target)
        if fault != "absent":
            proofs[target] = approved_proof(target, part["metadata"]["evidence"], fault)
            if fault == "partial":
                proofs[target] = {key: proofs[target][key] for key in ("target", "evidence")}
    require(exercise(db, scope, initial, reference, observed, ledger, marker, plans, reports, receipts, now,
                     lambda: True, releases=releases, proofs=proofs) == "sealed")


def synthetic(db):
    from test_image_scan import exception
    from test_runtime_plan import NOW

    check = TestCase()
    day = timedelta(days=1)
    midnight = NOW.replace(hour=0)
    tomorrow = midnight + day
    last_second = tomorrow - timedelta(seconds=1)
    a, b = [exception(image="registry.invalid/images/" + key, expires=when.date().isoformat())
            for key, when in (("a", NOW), ("b", tomorrow))]
    text = json.dumps(dict(exceptions=[a, b]))
    extension = json.dumps(dict(exceptions=[dict(a, expires=b["expires"]), b]))
    provider = Provider()
    fresh(db, "lab", last_second)
    start(db, last_second, text)
    check.assertEqual(tick(db), "evaluated")
    check.assertFalse(pending(db))
    race_change(db, tomorrow, "lab", text)
    check.assertEqual(tick(db), "held")
    check.assertEqual(db("SELECT health_open('lab0',context,expected,starts,deadline) "
                         "FROM intakes WHERE batch='lab'"), "t")
    change(db, tomorrow, "lab0", text)
    check.assertEqual(tick(db), "held")
    fresh(db, "lab1", tomorrow)
    change(db, tomorrow, "lab1", text)
    race_change(db, tomorrow, "lab1", extension)
    check.assertEqual(tick(db), "evaluated")
    check.assertFalse(pending(db))

    change(db, tomorrow, "lab1", text)
    with ThreadPoolExecutor(2) as pool:
        check.assertEqual(list(pool.map(tick, (db, db))), ["evaluated", "evaluated"])
    batch, = pending(db)
    change(db, tomorrow, "lab1", text, granted=False)
    send(db, provider, batch)
    check.assertFalse(provider.effects)
    check.assertEqual(tick(db), "held")
    change(db, tomorrow, "lab1", text)
    check.assertEqual(tick(db), "evaluated")
    send(db, provider, batch, lose_reply=True)
    check.assertEqual(len(provider.effects), 1)
    change(db, tomorrow, "lab1", extension)
    check.assertEqual(tick(db), "evaluated")
    drain(db, provider)
    check.assertEqual(db("SELECT count(*) FROM attempts WHERE state='dispatching'"), "0")
    check.assertEqual(len(provider.effects), 1)
    change(db, tomorrow, "lab1", text)
    check.assertEqual(tick(db), "evaluated")
    drain(db, provider)
    check.assertEqual([x[2] for x in provider.effects], ["repo", "alerts"])
    unused = json.dumps(dict(exceptions=[dict(a, findings=[dict(id="unrelated", package="missing")])]))
    for policy in (unused, "invalid"):
        change(db, tomorrow, "lab1", policy)
        check.assertEqual(tick(db), "held")
        check.assertFalse(pending(db))
    change(db, tomorrow + timedelta(hours=1), "lab1", text)
    check.assertEqual(tick(db), "held")
    check.assertFalse(pending(db))

    for number in (2, 3):
        now = midnight + number * day
        batch = "lab" + str(number)
        fresh(db, batch, now)
        change(db, now, batch, text)
        check.assertEqual(tick(db), "evaluated")
        drain(db, provider)
        check.assertEqual(len(provider.effects), 3)

    cleared = json.dumps(dict(exceptions=[dict(entry, expires=now.date().isoformat()) for entry in (a, b)]))
    change(db, now, batch, cleared)
    check.assertEqual(tick(db), "evaluated")
    check.assertFalse(pending(db))
    change(db, now, batch, text)
    check.assertEqual(tick(db), "evaluated")
    drain(db, provider)
    check.assertEqual([x[2] for x in provider.effects], ["repo", "alerts", "alerts", "alerts"])
    check.assertFalse(db("SELECT claim(1,'lab3','third-party')"))
