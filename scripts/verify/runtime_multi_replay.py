"""Bounded OS scan replay. The private harness owns the catalog, clock and launch receipts."""

from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
import json
from pathlib import Path
from uuid import UUID

from runtime_coverage_replay import allowed
from runtime_health import Slot
from runtime_intake import revision
from runtime_intake_replay import literal
from runtime_inventory import INVALID, require
from runtime_multi import check_report, classify, plan_target
from runtime_notice_recovery import Provider
from runtime_reports import timestamp


SOURCES = {"daily": ("A", "B"), "runtime": ("A", "C")}


def register(db, scope, initial, reference, ledger, marker, plans, receipts, unlisted, now, releases, proofs):
    targets = {key: plan_target(plan) for key, plan in plans.items()}
    expected = {source: sorted(targets[k] for k in keys) for source, keys in SOURCES.items()}
    launches = {source: {targets[k]: receipts.get(source + ":" + k) for k in keys}
                for source, keys in SOURCES.items()}
    references = {} if proofs is None else proofs
    require(references.keys() <= set(releases) <= set(targets.values()))
    context = dict(repository="example/repo", approved="fixture", environments=["lab"], release=sorted(releases),
                   dependencies=sorted(set(targets.values()) - set(releases)), catalog=[], references=references,
                   policy=revision([]),
                   date=now.date().isoformat(), scope=scope, inputs=revision(plans), receipts=launches,
                   trace=revision([initial, reference, ledger, marker]), unlisted=unlisted)
    slot = Slot(plans["A"]["batch"], context, expected, timestamp(plans["A"]["starts"]), timestamp(plans["A"]["deadline"]))
    require(slot.register(db) == "t")
    db(f"""INSERT INTO coverage(batch, reference, reports, checkpoint)
           VALUES ('{slot.batch}', {literal(reference)}, '{{}}', {literal(initial)}::jsonb #>> '{{}}')""")
    return slot


def record(source, plan, report, receipt, now):
    batch = plan["batch"]
    require(batch.isascii() and batch.isalnum())
    try:
        part = dict(check_report(plan, source, report, receipt, now), receipt=receipt)
    except ValueError as error:
        require(str(error) in ("invalid_reports", "unsupported", "scanner_errors", "db_errors"))
        return f"SELECT record_part('{batch}',NULL,NULL,NULL,'{error}')"
    return f"SELECT record_part('{batch}','{source}','{plan_target(plan)}',{literal(part)},NULL)"


def notices(db, categories):
    provider = Provider()
    for category in ("third-party", "inventory", "health"):
        claim = f"SELECT claim(1,'lab','{category}')"
        if category in categories:
            for destination in ("repo", "alerts"):
                attempt = db(claim)
                require(attempt and db(f"SELECT dispatch(1,'{attempt}')") == "t")
                receipt = provider.send(1, attempt, destination)
                require(not db(claim))
                for _ in range(2):
                    require(provider.confirm(db, 1, attempt, destination, receipt))
        require(not db(claim))
    require(len(provider.effects) == 2 * len(categories))


def exercise(db, scope, initial, reference, observed, ledger, marker, plans, reports, receipts, now,
             granted, fault=None, releases=(), proofs=None):
    if db("SELECT to_regclass('scan_parts') IS NULL") == "t":
        for schema in ("runtime_coverage", "runtime_multi"):
            db(Path(__file__).with_name(schema + ".sql").read_text())
    try:
        unlisted = classify(scope, initial, reference, observed, ledger, marker, plans)
    except INVALID:
        unlisted = None
    slot = register(db, scope, initial, reference, ledger, marker, plans, receipts, unlisted, now, releases, proofs)
    batch = slot.batch
    reader, _, cursor = json.loads(db(f"SELECT resume_trace('{batch}')"))

    def finish(at=now):
        return db(f"SELECT finish_multi('{batch}','{reader}',{allowed(granted)},'{at.isoformat()}')")

    def append(index):
        event = observed[index]
        return db(f"SELECT record_event('{batch}','{reader}',{index},{literal(cursor)}::jsonb #>> '{{}}',"
                  f"{literal(event)},{allowed(granted)})")

    if unlisted is None:
        db(f"SELECT record_part('{batch}',NULL,NULL,NULL,'unresolved')")
    else:
        for index, item in enumerate(observed[:-1]):
            if append(index) != "t":
                return db(f"SELECT state FROM intakes WHERE batch='{batch}'")
            if item["kind"] != "LIST":
                cursor = item["version"]
        with ThreadPoolExecutor(max_workers=2) as pool:
            early = pool.submit(finish)
            frozen = append(len(observed) - 1)
            require(early.result() in ("collecting", "held"))
        if frozen != "t":
            return db(f"SELECT state FROM intakes WHERE batch='{batch}'")

    names = [source + ":" + key for source, keys in SOURCES.items() for key in keys]
    candidates = dict(reports)
    if fault == "missing":
        del candidates["runtime:C"]
    if fault in ("swapped", "mixed"):
        candidates["runtime:C"] = reports["daily:B"]
    statements = {}
    for name in names:
        source, key = name.split(":")
        receipt = receipts.get(name)
        if name in candidates or (isinstance(receipt, dict) and receipt.get("exit_code") != 0):
            statements[name] = record(source, plans[key], candidates.get(name), receipt, now)
    attempts = set()
    try:
        for name in receipts:
            attempts.add(UUID(receipts[name]["attempt"]))
    except INVALID:
        pass
    conflict = (not set(candidates) <= set(names) or not set(receipts) <= set(names)
                or len(attempts) != len(receipts))
    if conflict:
        db(f"SELECT record_part('{batch}',NULL,NULL,NULL,'conflict')")
    for name, statement in statements.items():
        if name == "runtime:C" and fault == "conflict":
            changed = deepcopy(reports[name])
            changed["Results"][0]["Vulnerabilities"] = None
            rejected = record("runtime", plans["C"], changed, receipts[name], now)
            with ThreadPoolExecutor(max_workers=2) as pool:
                list(pool.map(db, (statement, rejected)))
            continue
        if name == "runtime:C":
            with ThreadPoolExecutor(max_workers=2) as pool:
                closing = pool.submit(finish)
                db(statement)
                result = closing.result()
                if unlisted:
                    require(result == "held")
            continue
        db(statement)
        if name == "daily:A" and fault is None:
            saved = db(f"SELECT evidence FROM scan_parts WHERE batch='{batch}' AND source='daily'")
            require(saved and json.loads(saved)["receipt"] == receipts[name])
            db(statement)
            require(db(f"SELECT evidence FROM scan_parts WHERE batch='{batch}' AND source='daily'") == saved)
    if unlisted is None:
        return db(f"SELECT state FROM intakes WHERE batch='{batch}'")
    state = finish()
    if state == "collecting":
        state = finish(slot.deadline)
    require(finish() == state)
    return state


def rehearsal(db, fault):
    from test_runtime_multi import sample

    args = sample()
    scope, initial, reference, observed, ledger, marker, plans, reports, receipts, now = args
    if fault in ("unlisted", "unknown", "mixed"):
        row = deepcopy(ledger[-1])
        row[0], row[3] = "outside", "e" * 64
        row[6:8] = ["sha256:" + digit * 64 for digit in "56"]
        if fault == "unknown":
            row[7] = ""
        ledger.append(row)
        for trace in (reference, observed):
            trace.insert(-1, dict(kind="ADDED", version="rv-u", uid="outside", nonce="", instances=[row]))
    if fault == "disagree":
        reports["runtime:A"]["Results"][0]["Vulnerabilities"] = []
        receipts["runtime:A"]["report"] = revision(reports["runtime:A"])
    if fault == "duplicate":
        receipts["runtime:C"]["attempt"] = receipts["daily:A"]["attempt"]
    state = exercise(db, *args, lambda: True, fault)
    require(state == ("sealed" if fault is None else "held"))
    positives = db("SELECT count(*) FROM scan_parts WHERE evidence->'findings' <> '[]'")
    require(positives == ("2" if fault == "disagree" else "3"))
    if fault == "missing":
        db(record("runtime", plans["C"], reports["runtime:C"], receipts["runtime:C"], now))
        require(db("SELECT state FROM intakes WHERE batch='lab'") == "held")
    if fault is None:
        require(db("SELECT jsonb_array_length(findings) FROM intakes WHERE batch='lab'") == "2")
        require(db("SELECT count(*) FROM scan_parts") == "4")
    categories = {"third-party"} if fault is None else {"health"}
    if fault in ("unlisted", "mixed"):
        categories.add("inventory")
    notices(db, categories)
