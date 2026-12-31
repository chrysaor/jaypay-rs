"""One offline Alpine fixture per private database. The harness owns the clock and reference."""

from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta
import json
from pathlib import Path
from unittest import TestCase
from uuid import UUID, uuid4

from image_scan import findings
from runtime_coverage import verify_trace
from runtime_health import Slot
from runtime_intake import metadata, revision, target_key
from runtime_intake_replay import literal
from runtime_inventory import INVALID, require
from runtime_plan import fixture, validate_result, work_key
from runtime_reports import timestamp
from runtime_shared import CHILD, PLATFORM, REPO, SCANNER, profile


def register(db, scope, initial, reference, ledger, marker, plan, receipts, now):
    target = target_key((REPO, CHILD, PLATFORM))
    expected = dict(daily=[target], runtime=[target])
    context = dict(repository="example/repo", approved="fixture", environments=["lab"], release=[],
                   dependencies=[target], catalog=[], references={}, policy=revision([]), date=now.date().isoformat(),
                   scope=scope, trace=revision([initial, reference, ledger, marker]), inputs=revision(plan),
                   scans=receipts)
    slot = Slot("lab", context, expected, timestamp(plan["starts"]), timestamp(plan["deadline"]))
    require(slot.register(db) == "t")
    return slot


def evidence(slot, plan, reports, now):
    require(plan["batch"] == "lab" and plan["epoch"] == 1)
    require(plan["scanner"] == SCANNER.split("@")[1] and plan["profile"] == profile("os"))
    receipts = slot.context["scans"]
    require(set(reports) == set(receipts) == {"daily", "runtime"})
    require(len({UUID(item["attempt"]) for item in receipts.values()}) == 2)
    require(len({timestamp(report["CreatedAt"]) for report in reports.values()}) == 2)
    target = target_key((plan["repo"], plan["child"], plan["platform"]))
    require(slot.expected == dict(daily=[target], runtime=[target]))
    snapshots = {}
    for name, report in reports.items():
        receipt = receipts[name]
        require(receipt["source"] == name and receipt["inputs"] == revision(plan) == slot.context["inputs"])
        require(receipt["report"] == revision(report))
        request = fixture(plan, name)
        work_key(request, now)
        validate_result(request, report, now)
        require(all(row["Class"] == "os-pkgs" for row in report["Results"]))
        rows = sorted({(target, item["id"], item["package"]) for item in findings(report)})
        require(rows)
        snapshots[name] = dict(source=name, batch="lab", binding=slot.context, history_complete=True,
                               inventory=[], gaps=[], covered=[target], findings=rows,
                               metadata={target: metadata(report, plan["db"], "0.76.2")})
    return snapshots


def allowed(granted):
    try:
        return "true" if granted() is True else "false"
    except Exception:
        return "false"


def exercise(db, scope, initial, reference, observed, ledger, marker, plan, reports, now,
             granted, receipts):
    db(Path(__file__).with_name("runtime_coverage.sql").read_text())
    slot = register(db, scope, initial, reference, ledger, marker, plan, receipts, now)
    try:
        verify_trace(scope, initial, reference, observed, ledger, marker, plan)
        snapshots = evidence(slot, plan, reports, now)
    except INVALID:
        return db("SELECT health_hold('lab', ARRAY['incomplete'])")
    db(f"""INSERT INTO coverage(batch, reference, reports, checkpoint)
           VALUES ('lab', {literal(reference)}, {literal(snapshots)}, {literal(initial)}::jsonb #>> '{{}}')""")
    check = TestCase()
    daily, runtime = snapshots["daily"], snapshots["runtime"]
    check.assertEqual(slot.submit(db, daily, now), "collecting")

    def rollback(sql):
        return db("BEGIN; " + sql + "; ROLLBACK")

    def resume():
        return json.loads(db("SELECT resume_trace('lab')"))

    def append(reader, ordinal, cursor, event, grant):
        return (f"SELECT record_event('lab','{reader}',{ordinal},{literal(cursor)}::jsonb #>> '{{}}',"
                f"{literal(event)},{grant})")

    with ThreadPoolExecutor(max_workers=2) as pool:
        readers = list(pool.map(lambda _: resume(), range(2)))
    check.assertNotEqual(readers[0], readers[1])
    reader, index, cursor = resume()
    check.assertEqual((index, cursor), (0, initial))
    for stale, _, _ in readers:
        check.assertEqual(db(append(stale, 0, initial, observed[0], "true")), "f")
    check.assertEqual(rollback(append(reader, 0, cursor, observed[0], "false")), "f")
    check.assertEqual(rollback(append(reader, 0, cursor, observed[-1], "true")), "f")
    check.assertEqual(rollback(f"SELECT ingest(1,'lab','runtime',{literal(slot.context)},"
                               f"{literal(runtime)},'{now.isoformat()}'); "
                               "SELECT state FROM intakes WHERE batch='lab'"), "held\nheld")
    check.assertEqual(rollback("SELECT health_ingest('lab','runtime'," + literal(runtime)
                               + ",'" + now.isoformat() + "')"), "held")
    check.assertEqual(rollback(f"SELECT health_tick('lab','{slot.deadline.isoformat()}')"), "held")
    for index, item in enumerate(observed):
        statement = append(reader, index, cursor, item, allowed(granted))
        if db(statement) != "t":
            return db("SELECT state FROM intakes WHERE batch='lab'")
        if item["kind"] != "LIST":
            cursor = item["version"]
        if index == len(observed) // 2 and index < len(observed) - 1:
            reader, position, checkpoint = resume()
            check.assertEqual((position, checkpoint), (index + 1, cursor))
            check.assertEqual(db(statement), "f")
    check.assertFalse(db("SELECT resume_trace('lab')"))

    def finish(report, permit, at=now):
        return f"SELECT finish_trace('lab','{reader}',{literal(report)},{permit},'{at.isoformat()}')"

    for sql in (finish(runtime, "false"), finish(dict(runtime, binding={}), "true"),
                finish(runtime, "true", slot.deadline)):
        check.assertEqual(rollback(sql), "held")
    if allowed(granted) != "true":
        return db(finish(runtime, "false"))
    check.assertEqual(rollback(finish(runtime, "true")), "sealed")
    check.assertEqual(db("SELECT state FROM intakes WHERE batch='lab'"), "collecting")
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda _: db(finish(runtime, allowed(granted))), range(2)))
    if "held" in results:
        return "held"
    check.assertEqual(results, ["sealed", "sealed"])
    check.assertEqual(db(finish(runtime, "true")), "sealed")
    check.assertEqual(rollback(finish(dict(runtime, findings=[]), "true")), "held")
    check.assertEqual(db("SELECT count(*) FROM intakes WHERE batch='lab' AND state='sealed' "
                         "AND findings <> '[]' AND causes = '{}'"), "1")
    return "sealed"


def synthetic(db, fault):
    from test_runtime_coverage import sample
    from test_runtime_plan import NOW, report_for, request

    scope, initial, reference, observed, ledger, marker, target = sample()
    plan = dict(request("daily"), **target)
    del plan["proof"]
    plan.update(batch="lab", scanner=SCANNER.split("@")[1], profile=profile("os"))
    reports = {name: report_for(plan, None) for name in ("daily", "runtime")}
    for report in reports.values():
        report["ArtifactName"] = REPO + "@" + CHILD
        report["Metadata"]["RepoDigests"] = [report["ArtifactName"]]
    reports["daily"]["CreatedAt"] = (NOW - timedelta(seconds=1)).isoformat()
    if fault == "expired":
        plan["db"]["NextUpdate"] = NOW.isoformat()
    receipts = {name: dict(source=name, inputs=revision(plan), report=revision(report), attempt=uuid4().hex)
                for name, report in reports.items()}
    candidate = dict(reports)
    if fault == "missing":
        del candidate["runtime"]
    elif fault == "copied":
        candidate["runtime"] = candidate["daily"]
    elif fault == "replay":
        candidate["runtime"] = dict(reports["runtime"], CreatedAt=(NOW - timedelta(seconds=2)).isoformat())
    elif fault == "gap":
        observed.pop(2)
    state = exercise(db, scope, initial, reference, observed, ledger, marker, plan, candidate, NOW,
                     lambda: True, receipts)
    if fault is None:
        require(state == "sealed")
    else:
        require(state == "held" and db("SELECT state FROM intakes WHERE batch='lab'") == "held")
        slot = register(db, scope, initial, reference, ledger, marker, plan, receipts, NOW)
        if fault != "expired":
            for snapshot in evidence(slot, plan, reports, NOW).values():
                require(slot.submit(db, snapshot, NOW) == "held")
