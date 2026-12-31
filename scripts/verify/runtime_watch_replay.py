"""Synthetic watches in a private database. No Kubernetes connection or scan dispatch."""

from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
import json
from pathlib import Path
from unittest import TestCase

from runtime_health import sweep
from runtime_intake_replay import literal
from runtime_inventory import require
from runtime_watch import Stream, token
from test_runtime_watch import pod


class Store:
    def __init__(self, db, slot, initial):
        require(token(initial) and slot.register(db) == "t")
        self.db = db
        self.batch = slot.batch
        self.initial = initial

    def open(self):
        row = self.db(f"SELECT watch_open('{self.batch}', {literal(self.initial)}::jsonb #>> '{{}}')")
        require(row)
        return json.loads(row)

    def advance(self, generation, previous, version, observation):
        value = literal(observation) if observation else "NULL"
        return self.db(f"SELECT watch_step('{self.batch}', '{generation}',"
                       f" {literal(previous)}::jsonb #>> '{{}}', {literal(version)}::jsonb #>> '{{}}',"
                       f" {value}, NULL)") == "t"

    def stop(self, generation, reason):
        require(reason in ("disconnect", "expired", "denied", "invalid"))
        self.db(f"SELECT watch_step('{self.batch}', '{generation}', NULL, NULL, NULL, '{reason}')")


def watch_cases(db, slots, reports, provider, now):
    db(Path(__file__).with_name("runtime_watch.sql").read_text())
    check = TestCase()
    a, b, c = slots

    def connect(slot, version="new-list"):
        return Stream(Store(db, slot, version), lambda: True, lambda: None)

    unopened = replace(c, batch="D")
    Store(db, unopened, "list")
    daily, runtime = reports(unopened)
    check.assertEqual(unopened.submit(db, daily, now), "collecting")
    check.assertEqual(unopened.submit(db, runtime, now), "held")
    with check.assertRaises(ValueError):
        connect(unopened)

    original = connect(a, "list")
    check.assertTrue(original.feed(pod(version="rv'1")))
    check.assertFalse(original.store.advance(original.generation, "list", "rv'1", ("ADDED", "pod")))
    check.assertEqual(db("SELECT state FROM intakes WHERE batch='A'"), "collecting")
    with ThreadPoolExecutor(max_workers=2) as pool:
        readers = list(pool.map(connect, (a, a)))
    check.assertEqual([reader.version for reader in readers], ["rv'1"] * 2)
    check.assertFalse(original.feed(pod("DELETED", "stale")))
    event = pod("DELETED", "rv-2")
    with ThreadPoolExecutor(max_workers=2) as pool:
        results = list(pool.map(lambda reader: reader.feed(event), readers))
    check.assertCountEqual(results, [False, True])
    reader = readers[results.index(True)]
    check.assertTrue(reader.feed(event))
    check.assertTrue(reader.feed(pod("BOOKMARK", "rv-3")))
    rollback = Store(lambda sql: db("BEGIN; " + sql + "; ROLLBACK"), a, "list")
    check.assertTrue(rollback.advance(reader.generation, "rv-3", "rollback", ("ADDED", "discard")))
    reader.disconnect()
    check.assertEqual(db("SELECT count(*) FROM observations"), "2")
    check.assertEqual(db("SELECT count(*) FROM observations WHERE kind='DELETED' AND uid='pod'"), "1")

    reader = connect(a)
    check.assertEqual(reader.version, "rv-3")
    check.assertFalse(reader.feed({"type": "ERROR", "object": {"code": 410}}))
    with check.assertRaises(ValueError):
        connect(a)
    for snapshot in reports(a):
        check.assertEqual(a.submit(db, snapshot, now), "held")
    for _ in range(2):
        sweep(db, provider, [a], now)
    check.assertEqual([effect[2] for effect in provider.effects], ["repo", "alerts"])
    check.assertEqual(db("SELECT 'expired' = ANY(causes) FROM intakes WHERE batch='A'"), "t")

    reader = connect(b)
    reader.granted = lambda: False
    check.assertFalse(reader.check())
    with check.assertRaises(ValueError):
        connect(b)
    check.assertEqual(db("SELECT 'denied' = ANY(causes) FROM intakes WHERE batch='B'"), "t")

    reader = connect(c)
    check.assertEqual(reader.version, "new-list")
    check.assertTrue(reader.feed(pod()))
    daily, runtime = reports(c)
    check.assertEqual(c.submit(db, daily, now), "collecting")
    check.assertEqual(c.submit(db, runtime, now), "held")
    check.assertFalse(reader.feed(pod("DELETED", "late")))
    check.assertEqual(db("SELECT count(*) FROM intakes WHERE state='held'"), "4")
