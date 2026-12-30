import json
from concurrent.futures import ThreadPoolExecutor
from time import monotonic, sleep
from unittest import TestCase
from uuid import UUID


def exercise(db):
    check = TestCase()
    start = "2026-12-28T23:00:00Z"
    middle = "2026-12-28T23:15:00Z"
    deadline = "2026-12-28T23:30:00Z"
    midnight = "2026-12-29T00:00:00Z"
    later = "2026-12-29T01:00:00Z"
    context = dict(repository="example/repo", approved="0.22.0", policy="v1", date="2026-12-28",
                   environments=["dev"], catalog=["t"], release=["t"], dependencies=[], references={})
    expected = dict(daily=["t"], runtime=["t"])
    database = dict(Version=2, UpdatedAt=start, NextUpdate=later)
    metadata = dict(db=database, created=start, scanner="0.76.2")
    clean = dict(covered=["t"], findings=[], gaps=[], inventory=[], metadata=dict(t=metadata), history_complete=True)
    empty = dict(clean, covered=[], metadata={})
    finding = ["t", "adv", "pkg"]

    def open_batch(batch, end=deadline):
        check.assertEqual(db(f"SELECT health_open('{batch}','{json.dumps(context)}',"
                             f"'{json.dumps(expected)}','{start}','{end}')"), "t")

    def ingest(batch, source, at, report=clean):
        snapshot = dict(report, source=source, binding=context, batch=batch)
        return db(f"SELECT health_ingest('{batch}','{source}','{json.dumps(snapshot)}','{at}')")

    def tick(batch, at):
        return db(f"SELECT health_tick('{batch}','{at}')")

    def causes(batch, *required, exact=False):
        actual = json.loads(db(f"SELECT to_json(causes) FROM intakes WHERE batch='{batch}'"))
        check.assertEqual(len(actual), len(set(actual)))
        check.assertEqual(set(actual) & {"missing_daily", "missing_runtime"},
                          set(required) & {"missing_daily", "missing_runtime"})
        for reason in required:
            check.assertIn(reason, actual)
        if exact or not required:
            check.assertCountEqual(actual, required)

    open_batch("silent")
    check.assertEqual(tick("silent", middle), "collecting")
    check.assertEqual(tick("silent", deadline), "held")
    causes("silent", "missing_daily", "missing_runtime")
    for source in expected:
        check.assertEqual(ingest("silent", source, deadline), "held")
    check.assertEqual(tick("silent", midnight), "held")
    causes("silent", "missing_daily", "missing_runtime")

    open_batch("exact")
    check.assertEqual(ingest("exact", "runtime", middle), "collecting")
    check.assertEqual(ingest("exact", "daily", deadline), "held")
    causes("exact", "missing_daily")

    open_batch("queued")
    check.assertEqual(ingest("queued", "daily", start), "collecting")
    advance = """
        BEGIN;
        SELECT lock_authority(1);
        UPDATE intakes SET fixture_time=deadline WHERE batch='queued';
        SET LOCAL application_name='health-clock';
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
        COMMIT;
    """
    with ThreadPoolExecutor(max_workers=1) as pool:
        holder = pool.submit(db, advance)
        timeout = monotonic() + 10
        while db("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() "
                 "AND application_name='health-clock'") != "1":
            if holder.done():
                holder.result()
                check.fail("The clock advanced before the final submission waited")
            check.assertLess(monotonic(), timeout)
            sleep(0.02)
        result = ingest("queued", "runtime", middle)
        check.assertEqual(holder.result(), "t")
        check.assertEqual(result, "held")
    causes("queued", "missing_runtime")

    outage = dict(empty, gaps=["db_errors:t"])
    open_batch("replay")
    check.assertEqual(ingest("replay", "runtime", start), "collecting")
    check.assertEqual(ingest("replay", "daily", middle), "sealed")
    check.assertEqual(ingest("replay", "daily", later, outage), "held")
    causes("replay", "conflict", "db_errors", exact=True)

    for batch in ("swept", "skipped"):
        open_batch(batch)
        check.assertEqual(ingest(batch, "daily", start, outage), "held")
        causes(batch, "db_errors")
        if batch == "swept":
            check.assertEqual(tick(batch, deadline), "held")
            causes(batch, "db_errors", "missing_runtime")
        check.assertEqual(ingest(batch, "runtime", deadline, dict(clean, findings=[finding])), "held")
        causes(batch, "db_errors", "missing_runtime")
        check.assertEqual(json.loads(db(f"SELECT findings FROM intakes WHERE batch='{batch}'")), [finding])

    for batch, report, reason in (
            ("empty", empty, "missing_reports"),
            ("failed", dict(empty, gaps=["scanner_errors:t"]), "scanner_errors"),
            ("prior", dict(clean, metadata=dict(t=dict(metadata, created="2026-12-28T22:59:59Z",
                                                        db=dict(database, UpdatedAt="2026-12-28T22:00:00Z")))),
             "stale_report"),
            ("future", dict(clean, metadata=dict(t=dict(metadata, created=deadline))), "stale_report"),
            ("updated", dict(clean, metadata=dict(t=dict(metadata, db=dict(database, UpdatedAt=middle)))), "db_errors")):
        open_batch(batch)
        check.assertEqual(ingest(batch, "daily", middle, report), "held")
        causes(batch, reason)

    open_batch("expired")
    short = dict(clean, metadata=dict(t=dict(metadata, db=dict(database, NextUpdate=middle))))
    check.assertEqual(ingest("expired", "runtime", start, short), "collecting")
    check.assertEqual(ingest("expired", "daily", middle), "held")
    causes("expired", "db_errors")

    open_batch("rollover", later)
    check.assertEqual(ingest("rollover", "daily", middle), "collecting")
    check.assertEqual(ingest("rollover", "runtime", midnight), "held")
    causes("rollover", "policy_date")

    open_batch("fresh")
    check.assertEqual(ingest("fresh", "daily", start), "collecting")
    check.assertEqual(ingest("fresh", "runtime", middle), "sealed")
    check.assertEqual(tick("fresh", later), "sealed")
    for source in expected:
        check.assertEqual(ingest("fresh", source, later), "sealed")
    causes("fresh")
    check.assertEqual(db("SELECT claim(1,'fresh','health')"), "")
    causes("silent", "missing_daily", "missing_runtime")
    check.assertEqual(ingest("fresh", "runtime", later, dict(clean, findings=[finding])), "held")
    causes("fresh", "conflict", exact=True)
    attempt = UUID(db("SELECT claim(1,'fresh','health')"))
    check.assertEqual(db("SELECT stop_episode(1,'health')"), "t")
    check.assertEqual(db(f"SELECT dispatch(1,'{attempt}')"), "f")
    check.assertEqual(db("SELECT claim(1,'silent','health')"), "")
