"""End-to-end rehearsal with synthetic authority, private evidence and simulated effects."""

from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from datetime import timedelta
from functools import partial
import json
from multiprocessing import get_context
from tempfile import TemporaryDirectory
from pathlib import Path
import subprocess
import sys
from unittest import TestCase

from runtime_access import Broker, session
from runtime_access_cases import exercise
from runtime_health import Slot
from runtime_intake import target_key
from runtime_intake_replay import literal
from runtime_inventory import require
from runtime_notice_recovery import Provider, docker, postgres, query
from runtime_unlisted import classify
from test_runtime_reports import NOW
from test_runtime_unlisted import inputs


def prepare(admin, batch, daily=True):
    plan, observations, proofs = inputs()
    plan["batch"] = batch
    proofs[0]["batch"] = batch
    replica = dict(uid="PRIVATE-CANARY", containerID="containerd://" + "e" * 64)
    observations.append(dict(observations[0], **replica))
    proofs.append(dict(proofs[0], **replica))
    records, gaps = classify(plan, observations, proofs)
    require(len(records) == 2 and not gaps)
    context = dict(repository=plan["repository"], environments=[plan["environment"]], approved="0.23.0", policy="v1",
                   date=NOW.date().isoformat(), catalog=[], references={}, scope=plan["scope"],
                   cluster=plan["cluster"], namespace=plan["namespace"], release_revision=plan["release_revision"],
                   dependency_revision=plan["dependency_revision"],
                   release=list(map(target_key, plan["releases"])), dependencies=[])
    targets = context["release"] if batch == "mixed" else []
    slot = Slot(batch, context, dict(daily=targets, runtime=targets), NOW - timedelta(minutes=1), NOW + timedelta(minutes=1))
    require(slot.register(admin) == "t")
    require(plan["scope"] == "primary")
    admin(f"INSERT INTO inventory_proofs(batch,scope,observations) VALUES ('{batch}','{plan['scope']}',{literal(records)})")
    snapshot = dict(batch=batch, binding=context, source="runtime", history_complete=True,
                    covered=[], gaps=gaps, inventory=[], findings=[], metadata={})
    if daily:
        report = dict(snapshot, source="daily")
        if targets:
            db = dict(Version=2, UpdatedAt=slot.start.isoformat(), NextUpdate=slot.deadline.isoformat())
            report.update(covered=targets, findings=[[targets[0], "ADV-1", "example"]],
                          metadata={targets[0]: dict(created=NOW.isoformat(), scanner="0.76.2", db=db)})
        require(slot.submit(admin, report, NOW) == "collecting")
    return records, snapshot


def dispatch(broker, publisher, provider, attempt):
    require(attempt["message"] == {"count": 1, "link": "https://private.invalid/inventory"})
    if broker.dispatch(publisher, attempt["id"]):
        return provider.send(1, attempt["id"], attempt["destination"])
    return None


def restart(container, database, fence, batch):
    reader, publisher = object(), object()
    broker = Broker(container, database, fence.read_text, reader, publisher)
    return broker.reserve(publisher, batch) is None, bool(broker.read(reader, "primary", batch))


def replay(container, admin, fence):
    check = TestCase()
    reader, publisher, adapter = object(), object(), object()
    fence.write_text("postgres")
    broker = Broker(container, "postgres", fence.read_text, reader, publisher, adapter)
    provider = Provider()
    record = partial(broker.record, adapter, now=NOW)
    check.assertIsNone(broker.read(None, "primary", "access"))
    check.assertIsNone(broker.read("reviewer", "primary", "access"))
    check.assertIsNone(broker.read(reader, "secondary", "access"))
    check.assertIsNone(broker.read(reader, "primary", "absent"))
    admin("REVOKE EXECUTE ON FUNCTION read_reports FROM reviewer")
    try:
        check.assertIsNone(broker.read(reader, "primary", "access"))
    finally:
        admin("GRANT EXECUTE ON FUNCTION read_reports TO reviewer")
    records, snapshot = prepare(admin, "wrongscope")
    admin("UPDATE intakes SET context=jsonb_set(context,'{scope}',to_jsonb('secondary'::text)) WHERE batch='wrongscope'")
    snapshot["binding"]["scope"] = "secondary"
    check.assertEqual(record(records, snapshot), "held")
    check.assertIsNone(broker.read(reader, "primary", "wrongscope"))
    check.assertIsNone(broker.reserve(publisher, "wrongscope"))
    records, snapshot = prepare(admin, "forged")
    check.assertEqual(record(records, dict(snapshot, inventory=["caller"])), "held")
    check.assertIsNone(broker.reserve(publisher, "forged"))
    check.assertIsNone(broker.read(reader, "primary", "forged"))

    for name, extra in (("raw", dict(raw="RAW-CANARY")), ("meta", dict(metadata=dict(raw="RAW-CANARY")))):
        records, snapshot = prepare(admin, name)
        check.assertEqual(record(records, dict(snapshot, **extra)), "held")
        check.assertIsNone(broker.reserve(publisher, name))
        check.assertEqual(admin(f"SELECT snapshots::text LIKE '%RAW-CANARY%' FROM intakes WHERE batch='{name}'"), "f")
    records, snapshot = prepare(admin, "denied")
    check.assertIsNone(broker.record(reader, records, snapshot, NOW))
    admin("REVOKE EXECUTE ON FUNCTION record_inventory FROM adapter")
    try:
        check.assertEqual(record(records, snapshot), "held")
    finally:
        admin("GRANT EXECUTE ON FUNCTION record_inventory TO adapter")
    check.assertEqual(admin("SELECT eligible('denied','health')"), "t")
    check.assertIsNone(broker.reserve(publisher, "denied"))

    records, snapshot = prepare(admin, "first")
    check.assertEqual(record(records, snapshot), "sealed")
    check.assertEqual(broker.read(reader, "primary", "first"), records)
    check.assertEqual(admin("SELECT eligible('first','health')"), "f")
    check.assertIsNone(broker.reserve(None, "first"))
    check.assertIsNone(broker.reserve(reader, "first"))
    first = broker.reserve(publisher, "first")
    check.assertFalse(broker.dispatch(reader, first["id"]))
    changed = [dict(row, proof="0" * 64) for row in records]
    check.assertEqual(record(changed, snapshot), "held")
    check.assertFalse(broker.dispatch(publisher, first["id"]))
    check.assertEqual(admin(f"SELECT retire(1,'{first['id']}',true,false)"), "f")
    check.assertEqual(admin(f"SELECT retire(1,'{first['id']}',true,true)"), "t")

    records, snapshot = prepare(admin, "next")
    check.assertEqual(record(records, snapshot), "sealed")
    issue = broker.reserve(publisher, "next")
    receipt = dispatch(broker, publisher, provider, issue)
    check.assertTrue(provider.confirm(admin, 1, issue["id"], "repo", receipt))
    alert = broker.reserve(publisher, "next")
    check.assertEqual(record([], snapshot), "held")
    check.assertFalse(broker.dispatch(publisher, alert["id"]))
    check.assertEqual(admin(f"SELECT retire(1,'{alert['id']}',true,true)"), "t")

    records, snapshot = prepare(admin, "uncovered")
    check.assertEqual(record(records, snapshot), "sealed")
    check.assertEqual(record(records, snapshot), "sealed")
    check.assertEqual(admin("SELECT eligible('uncovered','health')"), "f")
    item = broker.reserve(publisher, "uncovered")
    with ThreadPoolExecutor(max_workers=2) as pool:
        replies = list(pool.map(lambda _: dispatch(broker, publisher, provider, item), range(2)))
    check.assertEqual(replies.count(None), 1)
    # Reopen with no local attempt state. The simulated provider still holds the lost reply.
    with ProcessPoolExecutor(max_workers=1, mp_context=get_context("spawn")) as pool:
        check.assertEqual(pool.submit(restart, container, "postgres", fence, "uncovered").result(timeout=45),
                          (True, True))
    check.assertTrue(provider.confirm(admin, 1, item["id"], "alerts", next(filter(bool, replies))))
    check.assertIsNone(broker.reserve(publisher, "uncovered"))
    check.assertEqual([row[2] for row in provider.effects], ["repo", "alerts"])

    totals = json.loads(admin("""
        SELECT jsonb_build_object('observations', jsonb_array_length(r.observations),
                                  'uncovered', jsonb_array_length(i.inventory))
        FROM private_reports r JOIN intakes i USING (batch)
        WHERE r.scope='primary' AND i.batch='uncovered'
    """))
    check.assertEqual(totals, dict(observations=2, uncovered=1))
    records, snapshot = prepare(admin, "mixed")
    check.assertEqual(record(records, dict(snapshot, gaps=["db_errors"])), "held")
    check.assertEqual(admin("SELECT eligible('mixed','health') AND can_publish_inventory('mixed')"), "t")
    check.assertEqual(admin("SELECT jsonb_array_length(findings) FROM intakes WHERE batch='mixed'"), "1")
    records, snapshot = prepare(admin, "late", daily=False)
    check.assertEqual(record(records, snapshot), "collecting")
    check.assertEqual(admin("SELECT health_tick('late',deadline) FROM intakes WHERE batch='late'"), "held")
    check.assertEqual(admin("SELECT eligible('late','health') AND can_publish_inventory('late')"), "t")
    pending = broker.reserve(publisher, "late")
    check.assertTrue(broker.read(reader, "primary", "late"))
    admin("CREATE DATABASE previous TEMPLATE postgres")
    admin("SELECT retire_scope('primary')")
    check.assertIsNone(broker.read(reader, "primary", "late"))
    check.assertFalse(broker.dispatch(publisher, pending["id"]))
    check.assertEqual(query(container, "previous", "SELECT count(*) FROM report_grants WHERE scope='primary'"), "1")
    fence.write_text("")
    restored = Broker(container, "previous", fence.read_text, reader, publisher, adapter)
    with ProcessPoolExecutor(max_workers=1, mp_context=get_context("spawn")) as pool:
        check.assertEqual(pool.submit(restart, container, "previous", fence, "late").result(timeout=45),
                          (True, False))
    check.assertIsNone(restored.read(reader, "primary", "late"))
    check.assertIsNone(restored.reserve(publisher, "late"))
    check.assertFalse(restored.dispatch(publisher, pending["id"]))
    fence.unlink()
    check.assertIsNone(broker.read(reader, "primary", "late"))
    check.assertIsNone(restored.reserve(publisher, "late"))
    check.assertEqual(admin("SELECT count(*) FROM attempts WHERE state='confirmed'"), "2")
    destinations = [row[2] for row in provider.effects]
    return dict(totals, issues=destinations.count("repo"), alerts=destinations.count("alerts"))


def run():
    with postgres(private=True) as container:
        admin = partial(query, container, "postgres", stderr=subprocess.PIPE)
        actor = partial(session, container, "postgres")
        for name in ("runtime_notice", "runtime_intake", "runtime_health", "runtime_access",
                     "runtime_inventory_delivery"):
            admin(Path(__file__).with_name(name + ".sql").read_text())
        exercise(admin, actor)
        with TemporaryDirectory() as directory:
            totals = replay(container, admin, Path(directory) / "active")
        logs = docker("logs", container, stderr=subprocess.STDOUT)
        require("PRIVATE-CANARY" not in logs and "RAW-CANARY" not in logs)
    return totals


if __name__ == "__main__":
    try:
        print(json.dumps(run(), sort_keys=True))
    except Exception:
        sys.exit("Image inventory and report access rehearsal failed")
