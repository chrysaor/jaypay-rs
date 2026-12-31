"""No network destination, credentials or external reports are accepted."""

from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor
from datetime import timedelta
from functools import partial
import json
from multiprocessing import get_context
from pathlib import Path
import subprocess
import sys
from time import monotonic
from unittest import TestCase

from runtime_coverage_replay import synthetic
from runtime_health import Slot, deliver, dispositions, observe, payload, reserve, sweep
from runtime_health_cases import exercise
from runtime_intake import binding, daily_snapshot, runtime_snapshot, target_key
from runtime_inventory import require
from runtime_multi_replay import rehearsal as multi_rehearsal
from runtime_notice_recovery import Provider, docker, postgres, query
from runtime_policy_replay import synthetic as policy_rehearsal
from runtime_release_replay import siblings, synthetic as release_rehearsal
from runtime_watch_replay import watch_cases
from test_runtime_inventory import AMD, ARM, REPO, fixture
from test_runtime_reports import FIXED, NOW, scan


class Simulated(Provider):
    def publish(self, attempt):
        require(attempt["message"] == payload())
        return self.send(1, attempt["id"], attempt["destination"])


def schedule():
    targets = {(REPO, AMD, "linux/amd64"), (REPO, ARM, "linux/arm64")}
    expected = {source: sorted(map(target_key, targets)) for source in ("daily", "runtime")}
    policy = '{"exceptions":[]}'
    context = binding(fixture(), NOW, policy)
    slots = [Slot(name, context, expected, NOW - timedelta(hours=1), NOW + timedelta(minutes=i))
             for i, name in enumerate(("A", "B", "C"))]

    def reports(slot):
        a, b = scan(AMD, "amd64"), scan(ARM, "arm64")
        a["report"]["Results"][0]["Vulnerabilities"] = [dict(FIXED, VulnerabilityID="PRIVATE-CANARY")]
        daily = daily_snapshot(slot.batch, fixture(), targets, [a, b], NOW, policy)
        if slot.batch == "B":
            a.update(exit_code=1, failure="database")
            b.update(exit_code=1)
        runtime = runtime_snapshot(slot.batch, dict(fixture(), reports=[a, b]), NOW, policy)
        return daily, runtime

    return slots, reports


def connect(container):
    return partial(query, container, "health", stderr=subprocess.PIPE)


def after_restart(container, effects, slots, now):
    provider = Simulated()
    provider.effects.extend(effects)
    db = connect(container)
    tick = sweep(db, provider, slots, now, configured=False)
    return provider.effects, observe(slots, now, tick, dispositions(db))


def rehearsal(container, admin):
    check = TestCase()
    db = connect(container)
    provider = Simulated()
    slots, reports = schedule()
    a, b, c = slots
    admin("ALTER DATABASE health ALLOW_CONNECTIONS false")
    try:
        with check.assertRaises(subprocess.CalledProcessError) as failure:
            sweep(db, provider, slots, NOW)
        check.assertIn("not currently accepting connections", failure.exception.stderr)
        check.assertEqual(observe(slots, NOW, None, None), {"storage", "silent"})
        check.assertFalse(provider.effects)
    finally:
        admin("ALTER DATABASE health ALLOW_CONNECTIONS true")

    # C submits before any sweep. An invalid submission must not reach public diagnostics.
    daily, runtime = reports(c)
    check.assertEqual(c.submit(db, daily, NOW), "collecting")
    with check.assertRaises(subprocess.CalledProcessError):
        c.submit(db, dict(runtime, extra="PRIVATE-CANARY\x00"), NOW)
    check.assertEqual(c.submit(db, runtime, NOW), "sealed")

    # A was never opened. A live tick that visits only B cannot mask A.
    tick = sweep(db, provider, [b], NOW)
    check.assertEqual(observe(slots, NOW, tick, dispositions(db)), {"missing_slot"})
    start = monotonic()
    tick = sweep(db, provider, slots, NOW, configured=False)
    detection = round((monotonic() - start) * 1000)
    check.assertEqual(observe(slots, NOW, tick, dispositions(db)), {"pending"})
    original = reserve(db, a)
    check.assertEqual(original["destination"], "repo")
    for snapshot in reports(a):
        check.assertEqual(a.submit(db, snapshot, NOW), "held")
    check.assertEqual(db("SELECT causes @> ARRAY['missing_daily','missing_runtime'] FROM intakes WHERE batch='A'"), "t")

    daily, runtime = reports(b)
    check.assertEqual(b.submit(db, daily, NOW), "collecting")
    check.assertEqual(b.submit(db, runtime, NOW), "held")
    check.assertEqual(db("SELECT causes @> ARRAY['db_errors','scanner_errors'] AND jsonb_array_length(findings)=1 "
                         "FROM intakes WHERE batch='B'"), "t")
    check.assertIsNone(reserve(db, b))
    check.assertEqual(reserve(db, a), original)
    with ThreadPoolExecutor(max_workers=2) as pool:
        check.assertCountEqual(pool.map(lambda _: deliver(db, provider, original), range(2)), [True, False])

    # The first publisher stops after issue confirmation. The next starts without webhook configuration.
    with ProcessPoolExecutor(max_workers=1, mp_context=get_context("spawn")) as pool:
        effects, problems = pool.submit(after_restart, container, provider.effects, slots, NOW).result(timeout=60)
    check.assertEqual(effects, provider.effects)
    check.assertEqual(problems, {"pending"})
    pending = reserve(db, a)
    check.assertEqual(pending["destination"], "alerts")
    check.assertEqual(db(f"SELECT dispatch(1,'{pending['id']}')"), "t")
    receipt = provider.publish(pending)
    check.assertFalse(provider.confirm(db, 1, pending["id"], "alerts", "wrong"))
    start = monotonic()
    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(lambda _: sweep(db, provider, slots, NOW), range(2)))
    check.assertEqual(observe(slots, NOW, NOW, dispositions(db)), {"pending"})
    check.assertTrue(provider.confirm(db, 1, pending["id"], "alerts", receipt))
    tick = sweep(db, provider, slots, c.deadline)
    check.assertFalse(observe(slots, c.deadline, tick, dispositions(db)))
    recovery = round((monotonic() - start) * 1000)
    destinations = [effect[2] for effect in provider.effects]
    check.assertEqual(destinations, ["repo", "alerts", "alerts"])
    check.assertEqual(json.loads(db("SELECT jsonb_agg(message) FROM attempts")), [payload()] * 3)
    return dict(issues=destinations.count("repo"), alerts=destinations.count("alerts"),
                detection_ms=detection, recovery_ms=recovery)


def run():
    with postgres(private=True) as container:
        admin = partial(query, container, "postgres", stderr=subprocess.PIPE)
        for name in ("runtime_notice", "runtime_intake", "runtime_health", "runtime_health_delivery"):
            admin(Path(__file__).with_name(name + ".sql").read_text())
        admin("CREATE DATABASE health TEMPLATE postgres")
        admin("CREATE DATABASE watch TEMPLATE postgres")
        watch = partial(query, container, "watch", stderr=subprocess.PIPE)
        watch_cases(watch, *schedule(), Simulated(), NOW)
        for index, fault in enumerate((None, "missing", "copied", "replay", "expired", "gap")):
            name = f"coverage{index}"
            admin(f"CREATE DATABASE {name} TEMPLATE postgres")
            coverage = partial(query, container, name, stderr=subprocess.PIPE)
            coverage(Path(__file__).with_name("runtime_watch.sql").read_text())
            synthetic(coverage, fault)
        faults = (None, "missing", "swapped", "duplicate", "unlisted", "mixed", "unknown", "conflict", "disagree")
        for index, fault in enumerate(faults):
            name = f"multi{index}"
            admin(f"CREATE DATABASE {name} TEMPLATE postgres")
            multi = partial(query, container, name, stderr=subprocess.PIPE)
            multi(Path(__file__).with_name("runtime_watch.sql").read_text())
            multi_rehearsal(multi, fault)
        for name, replay in (("policy", policy_rehearsal), ("proof", release_rehearsal), ("siblings", siblings)):
            admin(f"CREATE DATABASE {name} TEMPLATE postgres")
            policy = partial(query, container, name, stderr=subprocess.PIPE)
            policy(Path(__file__).with_name("runtime_watch.sql").read_text())
            replay(policy)
        exercise(admin)
        totals = rehearsal(container, admin)
        require("PRIVATE-CANARY" not in docker("logs", container, stderr=subprocess.STDOUT))
    return totals


def main(runner=run):
    try:
        totals = runner()
        require(set(totals) == {"issues", "alerts", "detection_ms", "recovery_ms"})
        require(all(type(value) is int for value in totals.values()))
    except Exception:
        print("Image scan health rehearsal failed", file=sys.stderr)
        return 1
    print(json.dumps(totals, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
