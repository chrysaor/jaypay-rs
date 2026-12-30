from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
from unittest import TestCase
from uuid import UUID


def exercise(db):
    check = TestCase()

    def race(left, right):
        ready = Barrier(2, timeout=10)

        def run(sql):
            ready.wait()
            return db(sql)

        with ThreadPoolExecutor(max_workers=2) as workers:
            return list(workers.map(run, (left, right)))

    def claim(batch, category="release"):
        return f"select claim(1,'{batch}','{category}')"

    def reserve(batch, category="release"):
        return UUID(db(claim(batch, category)))

    def dispatch(attempt):
        return f"select dispatch(1,'{attempt}')"

    def receipt(attempt, number, provider="discord", destination="alerts"):
        return db(f"select confirm(1,'{attempt}','{provider}','{destination}','{number}')")

    def retire(attempt, absent, fenced):
        return db(f"select retire(1,'{attempt}',{absent},{fenced})")

    check.assertEqual(db("""select plan(1,'ordered','["release","one"]',true)"""), "t")
    check.assertEqual(db("""select plan(1,'ordered','["one","release","one"]',true)"""), "t")
    check.assertEqual(db("""select plan(1,'before','["release"]',true)"""), "t")
    waiting = reserve("before")
    check.assertEqual(db("""select plan(1,'before','["release"]',false)"""), "f")
    check.assertEqual(db(dispatch(waiting)), "f")

    for batch in ("daily", "runtime"):
        check.assertEqual(db(f"""select plan(1,'{batch}','["release"]',true)"""), "t")
    check.assertEqual(db(claim("daily")), "")
    check.assertEqual(retire(waiting, True, True), "t")
    check.assertEqual(db(dispatch(waiting)), "f")
    claims = race(claim("daily"), claim("runtime"))
    check.assertEqual(claims.count(""), 1)
    issue = UUID(max(claims))
    check.assertEqual(db(claim("daily")), "")
    check.assertEqual(db(claim("runtime")), "")
    check.assertEqual(receipt(issue, 101, "github", "repo"), "f")
    check.assertCountEqual(race(dispatch(issue), dispatch(issue)), ["t", "f"])
    check.assertEqual(db(dispatch(issue)), "f")
    check.assertEqual(receipt(issue, 101), "f")
    check.assertEqual(receipt(issue, 101, "github", "other"), "f")
    check.assertEqual(db(claim("daily")), "")
    check.assertEqual(receipt(issue, 101, "github", "repo"), "t")
    check.assertEqual(receipt(issue, 101, "github", "repo"), "t")
    check.assertEqual(receipt(issue, 102, "github", "repo"), "f")

    first, second = reserve("daily"), reserve("runtime")
    check.assertEqual(len({issue, first, second}), 3)
    check.assertCountEqual(race(dispatch(first), dispatch(first)), ["t", "f"])
    check.assertEqual(db(claim("daily")), "")
    check.assertEqual(db(dispatch(first)), "f")
    check.assertEqual(receipt(first, 201), "t")
    check.assertEqual(db(dispatch(second)), "t")
    check.assertEqual(receipt(second, 201), "f")
    check.assertEqual(receipt(second, 202), "t")
    check.assertEqual(db(claim("daily")), "")
    check.assertEqual(db(claim("runtime")), "")

    check.assertEqual(db("""select plan(1,'lost','["third-party"]',true)"""), "t")
    lost = reserve("lost", "third-party")
    db(dispatch(lost))
    check.assertEqual(db(dispatch(lost)), "f")
    for absent, fenced in ((False, False), (False, True), (True, False)):
        check.assertEqual(retire(lost, absent, fenced), "f")
        check.assertEqual(db(claim("lost", "third-party")), "")
    check.assertEqual(retire(lost, True, True), "t")
    replacement = reserve("lost", "third-party")
    check.assertNotEqual(lost, replacement)
    check.assertEqual(receipt(lost, 103, "github", "repo"), "f")
    check.assertEqual(db(dispatch(lost)), "f")
    check.assertEqual(db(dispatch(replacement)), "t")
    check.assertEqual(receipt(replacement, 104, "github", "repo"), "t")

    check.assertEqual(db("""select plan(1,'gap','["release"]',false)"""), "f")
    check.assertEqual(db("""select plan(1,'gap','["release"]',true)"""), "f")
    check.assertEqual(db(claim("gap")), "")
    health = reserve("gap", "health")
    check.assertEqual(db(dispatch(health)), "t")
    check.assertEqual(receipt(health, 105, "github", "repo"), "t")

    for batch in ("held", "racing"):
        original = f"""select plan(1,'{batch}','["release","one"]',true)"""
        changed = f"""select plan(1,'{batch}','["release","two"]',true)"""
        check.assertEqual(db(original), "t")
        alert = reserve(batch)
        if batch == "held":
            check.assertEqual(db(changed), "f")
            check.assertEqual(db(dispatch(alert)), "f")
        else:
            sent, sealed = race(dispatch(alert), changed)
            check.assertEqual(sealed, "f")
            check.assertIn(sent, ("t", "f"))
            check.assertEqual(receipt(alert, 203), sent)
        check.assertEqual(db(original), "f")
        check.assertEqual(db(f"""select evidence @> '["one","two"]' from batches where batch='{batch}'"""), "t")
        check.assertEqual(db(dispatch(alert)), "f")
        check.assertEqual(db(claim(batch)), "")
        signal = reserve(batch, "health")
        check.assertEqual(db(dispatch(signal)), "t")
        check.assertEqual(receipt(signal, 204 if batch == "held" else 205), "t")
