"""Release proof and claim rehearsal. All authorities and destinations are local fixtures."""

from concurrent.futures import ThreadPoolExecutor
from datetime import timedelta
import json
from unittest import TestCase

from runtime_notice_recovery import Provider
from runtime_policy_replay import candidate, change, drain, fresh, pending, send, start, tick


def synthetic(db):
    from test_image_scan import exception
    from test_runtime_plan import NOW

    check = TestCase()
    provider = Provider()
    midnight = NOW.replace(hour=0) + timedelta(days=1)
    before = midnight - timedelta(seconds=1)
    policy = json.dumps(dict(exceptions=[
        exception(image=image, expires=before.date().isoformat())
        for image in ("jaypay/payment-service", "registry.invalid/images/b")
    ]))

    def observe(number, fault=None):
        batch = "lab" + str(number)
        fresh(db, batch, midnight, release=True, fault=fault)
        change(db, midnight, batch, policy)

    def count(field):
        return int(db(f"SELECT jsonb_array_length(decision->'{field}') FROM policy_clock"))

    fresh(db, "lab", before, release=True)
    check.assertFalse(db("SELECT claim(1,'lab','release')"))
    start(db, before, policy)
    check.assertEqual(tick(db), "evaluated")
    check.assertEqual(count("accepted"), 2)
    for category in ("release", "third-party"):
        check.assertFalse(db(f"SELECT claim(1,'lab','{category}')"))
    check.assertFalse(pending(db))

    for index, fault in enumerate(("absent", "truncated")):
        observe(index, fault)
        check.assertEqual(tick(db), "evaluated")
        check.assertEqual((count("held"), count("blocked")), (1, 1))
    other, = pending(db)
    check.assertFalse(db(f"SELECT claim(1,'{other}','release')"))
    drain(db, provider)
    check.assertEqual(len(provider.effects), 2)

    observe(2)
    with ThreadPoolExecutor(2) as pool:
        check.assertEqual(list(pool.map(tick, (db, db))), ["evaluated", "evaluated"])
    check.assertEqual((count("held"), count("blocked")), (0, 2))
    release, = set(pending(db)) - {other}
    check.assertFalse(db(f"SELECT claim(1,'{release}','third-party')"))
    reserved = db("SELECT id FROM attempts WHERE category='release' AND state='reserved'")
    check.assertTrue(reserved)
    stale = candidate(db)
    for index, fault in enumerate(("missing", "ambiguous", "platform", "source", "partial"), 3):
        observe(index, fault)
        check.assertEqual(db(stale), "retry")
        check.assertEqual(tick(db), "evaluated")
        check.assertEqual(count("held"), 1)
        check.assertEqual(db("SELECT jsonb_array_length(active) FROM policy_clock"), "2")
        check.assertEqual(db(f"SELECT dispatch(1,'{reserved}')"), "f")
        check.assertNotIn(release, pending(db))
        drain(db, provider)
        check.assertEqual(len(provider.effects), 2)

    observe(8)
    check.assertEqual(tick(db), "evaluated")
    check.assertEqual(set(pending(db)), {release, other})
    send(db, provider, release, lose_reply=True)
    check.assertEqual(len(provider.effects), 3)
    observe(9, "legacy")
    check.assertEqual(tick(db), "evaluated")
    drain(db, provider)
    check.assertEqual(db("SELECT count(*) FROM attempts WHERE state='dispatching'"), "0")
    check.assertEqual(len(provider.effects), 3)
    for index in (10, 11):
        observe(index)
        check.assertEqual(tick(db), "evaluated")
        drain(db, provider)
        check.assertEqual([x[2] for x in provider.effects], ["repo", "alerts"] * 2)
    check.assertEqual(db("SELECT count(*) FROM policy_changes"), "2")


def siblings(db):
    from test_runtime_plan import NOW

    check = TestCase()
    provider = Provider()
    policy = '{"exceptions":[]}'
    fresh(db, "lab", NOW)
    start(db, NOW, policy)
    check.assertEqual(tick(db), "evaluated")
    original, = pending(db)
    fresh(db, "lab1", NOW, release=True, fault="absent")
    change(db, NOW, "lab1", policy)
    check.assertEqual(tick(db), "evaluated")
    check.assertEqual(pending(db), [original])
    drain(db, provider)
    check.assertEqual(len(provider.effects), 2)
    fresh(db, "lab2", NOW)
    change(db, NOW, "lab2", policy)
    for _ in range(2):
        check.assertEqual(tick(db), "evaluated")
        drain(db, provider)
        check.assertEqual([x[2] for x in provider.effects], ["repo", "alerts", "alerts"])
