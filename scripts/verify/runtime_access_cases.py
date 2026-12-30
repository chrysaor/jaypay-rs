from concurrent.futures import ThreadPoolExecutor
import subprocess
from time import monotonic, sleep
from unittest import TestCase


def revoke_between_pages(admin, actor):
    wait_for_reader = """
        DO $$
        BEGIN
            LOOP
                PERFORM pg_stat_clear_snapshot();
                EXIT WHEN EXISTS (
                    SELECT FROM pg_stat_activity WHERE datname=current_database()
                    AND application_name='second-page' AND pg_backend_pid()=ANY(pg_blocking_pids(pid))
                );
                PERFORM pg_sleep(0.02);
            END LOOP;
        END;
        $$;
    """
    revoke = f"""
        BEGIN;
        SET LOCAL statement_timeout='10s';
        SELECT pg_advisory_lock(23);
        SET LOCAL application_name='revoking';
        {wait_for_reader}
        SELECT lock_authority(1);
        DELETE FROM report_grants WHERE scope='primary';
        SELECT pg_advisory_unlock(23);
        {wait_for_reader}
        COMMIT;
    """
    pages = """
        SET application_name='second-page';
        SELECT jsonb_array_length(read_reports('primary','access',0,1));
        SELECT pg_advisory_lock(23);
        SELECT pg_advisory_unlock(23);
        SELECT read_reports('primary','access',1,1) IS NULL;
    """
    check = TestCase()
    with ThreadPoolExecutor(max_workers=1) as pool:
        revoking = pool.submit(admin, revoke)
        deadline = monotonic() + 10
        while admin("SELECT count(*) FROM pg_stat_activity WHERE datname=current_database() "
                    "AND application_name='revoking'") != "1":
            if revoking.done():
                revoking.result()
                check.fail("Revocation did not wait for the reader")
            check.assertLess(monotonic(), deadline)
            sleep(0.02)
        result = actor("reviewer", pages)
        revoking.result()
        check.assertEqual(result.splitlines(), ["1", "", "t", "t"])


def exercise(admin, actor):
    check = TestCase()
    admin("""
        INSERT INTO private_reports VALUES
            ('primary','access','[{"uid":"PRIVATE-CANARY"},{"uid":"second"}]'),
            ('secondary','access','[{"uid":"other"}]');
        CREATE VIEW private_summary AS SELECT observations FROM private_reports;
    """)
    read = "SELECT read_reports('primary','access')"
    grants = dict(adapter=["inventory_denied", "record_inventory"], reviewer=["read_reports"],
                  publisher=["dispatch_inventory", "reserve_inventory"], outsider=[])
    for role, allowed in grants.items():
        functions = actor(role, """
            SELECT proname FROM pg_proc WHERE pronamespace = 'public'::regnamespace
              AND has_function_privilege(session_user, oid, 'EXECUTE') ORDER BY proname
        """)
        check.assertEqual(functions.splitlines(), allowed)
        check.assertEqual(actor(role, "SELECT session_user FROM pg_roles WHERE rolname=session_user "
                                "AND NOT rolsuper AND NOT rolbypassrls AND NOT rolcreaterole"), role)
        for statement in ("SELECT * FROM private_reports", "SELECT * FROM private_summary",
                          "SELECT * FROM intakes", "SELECT lock_authority(1)", "SET ROLE postgres",
                          "SELECT append_reports('primary','access','[]')", "SELECT retire_scope('primary')",
                          "SET SESSION AUTHORIZATION reviewer" if role != "reviewer" else "SET ROLE publisher",
                          read if role != "reviewer" else "DELETE FROM report_grants"):
            with check.assertRaises(subprocess.CalledProcessError) as failure:
                actor(role, statement)
            check.assertTrue("permission denied" in failure.exception.stderr)
            check.assertFalse("PRIVATE-CANARY" in failure.exception.stderr)

    def reader(sql):
        return actor("reviewer", sql)

    check.assertTrue("PRIVATE-CANARY" in reader(read))
    check.assertEqual(reader("SELECT read_reports('primary','access',1,1)->0->>'uid'"), "second")
    for statement in ("SELECT read_reports('secondary','access')", "SELECT read_reports('primary','unknown')",
                      "SELECT read_reports('unknown','access')", "BEGIN; SELECT read_reports('primary','access'); COMMIT",
                      "BEGIN; DECLARE paged CURSOR FOR SELECT read_reports('primary','access'); FETCH paged; COMMIT",
                      "BEGIN ISOLATION LEVEL REPEATABLE READ; SELECT read_reports('primary','access'); COMMIT"):
        check.assertEqual(reader(statement), "")
    revoke_between_pages(admin, actor)
    check.assertEqual(reader(read), "")
    admin("INSERT INTO report_grants VALUES ('primary','reviewer',clock_timestamp() - interval '1 second')")
    check.assertEqual(reader(read), "")
    admin("""
        UPDATE report_grants SET expires_at=clock_timestamp() + interval '1 hour' WHERE scope='primary';
        INSERT INTO report_grants VALUES ('secondary','reviewer',clock_timestamp() + interval '1 hour');
    """)
    check.assertEqual(reader("SELECT read_reports('secondary','access')->0->>'uid'"), "other")
    admin("""
        SELECT retire_scope('secondary');
        INSERT INTO report_scopes(scope) VALUES ('replacement');
        INSERT INTO private_reports VALUES ('replacement','access','[{"uid":"replacement"}]');
    """)
    check.assertEqual(reader("SELECT read_reports('secondary','access')"), "")
    check.assertEqual(reader("SELECT read_reports('replacement','access')"), "")
    check.assertEqual(admin("SELECT count(*) FROM private_reports WHERE scope='secondary'"), "1")
    check.assertTrue("PRIVATE-CANARY" in reader(read))
