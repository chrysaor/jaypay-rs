import json
import sqlite3
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

from rehearsal import batches, clock, guard, limits, stack


def docker(endpoint="unix:///var/run/docker.sock", volumes=""):
    def run(command):
        if command[:3] == ["docker", "context", "inspect"]:
            return endpoint
        if command[:3] == ["docker", "volume", "ls"]:
            return volumes
        raise AssertionError(command)
    return run


def nothing_listens(port):
    return False


class Guard(unittest.TestCase):
    def test_a_clean_local_machine_passes(self):
        guard.before_anything({"PATH": "/bin", "HOME": "/home/me"}, docker(), [5432, 8090], nothing_listens)

    def test_a_setting_that_names_another_place_stops_the_run(self):
        for name in ("PGHOST", "PGPASSWORD", "PGSERVICE", "DATABASE_URL", "KUBECONFIG", "AWS_PROFILE",
                     "AWS_ACCESS_KEY_ID", "SMOKE_WEB_URL", "SMOKE_CONTEXT"):
            with self.subTest(name=name), self.assertRaises(guard.Refused) as refused:
                guard.before_anything({"PATH": "/bin", name: "x"}, docker(), [], nothing_listens)
            self.assertIn(name, str(refused.exception))

    def test_a_docker_daemon_that_is_not_a_local_socket_stops_the_run(self):
        for endpoint in ("ssh://build@remote", "tcp://10.0.0.5:2376", "tcp://127.0.0.1:2375", "npipe:////./pipe/docker", ""):
            with self.subTest(endpoint=endpoint), self.assertRaises(guard.Refused):
                guard.before_anything({}, docker(endpoint), [], nothing_listens)
        with self.assertRaises(guard.Refused):
            guard.before_anything({"DOCKER_HOST": "tcp://10.0.0.5:2376"}, docker(), [], nothing_listens)
        guard.before_anything({"DOCKER_HOST": "unix:///run/user/1000/docker.sock"}, docker("ssh://never-asked"), [], nothing_listens)
        with self.assertRaises(guard.Refused):
            guard.before_anything({"DOCKER_HOST": "unix:///docker.sock", "DOCKER_CONTEXT": "remote"},
                                  docker("ssh://build@remote"), [], nothing_listens)

    def test_volumes_of_an_earlier_run_stop_the_run(self):
        with self.assertRaises(guard.Refused) as refused:
            guard.before_anything({}, docker(volumes="jaypay-rehearsal_postgres-18-data\n"), [], nothing_listens)
        self.assertIn("jaypay-rehearsal_postgres-18-data", str(refused.exception))

    def test_a_port_another_stack_holds_stops_the_run(self):
        with self.assertRaises(guard.Refused) as refused:
            guard.before_anything({}, docker(), [5432, 8090], lambda port: port == 8090)
        self.assertIn("8090", str(refused.exception))

    def test_only_the_project_of_the_rehearsal_is_driven(self):
        guard.project("jaypay-rehearsal")
        for name in ("jaypay", "jaypay-proven", "jaypay-rehearsal-2", ""):
            with self.subTest(name=name), self.assertRaises(guard.Refused):
                guard.project(name)
        with self.assertRaises(guard.Refused):
            stack.Stack("jaypay")

    def test_no_argument_names_an_address(self):
        self.assertFalse(guard.arguments([]).keep)
        self.assertTrue(guard.arguments(["--keep"]).keep)
        self.assertTrue(guard.arguments(["--down"]).down)
        for words in (["--web", "http://other"], ["--admin=http://other"], ["--money-url", "x"], ["--project", "jaypay"],
                      ["--env-file", "infra/docker/.env"], ["--docker-host", "ssh://x"], ["http://other"]):
            with self.subTest(words=words), self.assertRaises(guard.Refused):
                guard.arguments(words)

    def test_only_what_carries_the_name_and_the_label_is_removed(self):
        ours = {"Name": "jaypay-rehearsal_kafka-data", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}}
        self.assertEqual(guard.ours([ours]), ["jaypay-rehearsal_kafka-data"])
        for other in ({"Name": "jaypay_kafka-data", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}},
                      {"Name": "jaypay-rehearsal_kafka-data", "Labels": {"com.docker.compose.project": "jaypay"}},
                      {"Name": "jaypay-rehearsal_kafka-data", "Labels": None},
                      {"Name": "jaypay-rehearsal-2_kafka-data", "Labels": {"com.docker.compose.project": "jaypay-rehearsal-2"}},
                      {"Name": "/jaypay-kafka-1", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}}):
            with self.subTest(other=other), self.assertRaises(guard.Refused):
                guard.ours([ours, other])
        container = {"Name": "/jaypay-rehearsal-kafka-1", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}}
        self.assertEqual(guard.ours([container]), ["jaypay-rehearsal-kafka-1"])


class Removal(unittest.TestCase):
    def test_removal_never_prunes_and_names_each_volume(self):
        asked = []

        def run(command):
            asked.append(command)
            if command[:3] == ["docker", "volume", "ls"]:
                return "jaypay-rehearsal_kafka-data\n"
            if command[:3] == ["docker", "volume", "inspect"]:
                return '[{"Name": "jaypay-rehearsal_kafka-data", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}}]'
            if command[:3] == ["docker", "ps", "--all"]:
                return ""
            return ""
        with tempfile.TemporaryDirectory() as root:
            kept = Path(root) / stack.ENV
            kept.parent.mkdir()
            kept.write_text("")
            stack.Stack(run=run, root=Path(root)).remove()
            self.assertFalse(kept.exists())
        self.assertIn(["docker", "volume", "rm", "jaypay-rehearsal_kafka-data"], asked)
        self.assertFalse([command for command in asked if "prune" in command or "down" in command or "compose" in command])
        self.assertFalse([command for command in asked if command[:3] == ["docker", "volume", "rm"] and len(command) != 4])

    def test_a_volume_of_another_project_stops_the_removal(self):
        def run(command):
            if command[:3] == ["docker", "volume", "ls"]:
                return "jaypay_kafka-data\n"
            if command[:3] == ["docker", "volume", "inspect"]:
                return '[{"Name": "jaypay_kafka-data", "Labels": {"com.docker.compose.project": "jaypay-rehearsal"}}]'
            if command[:3] == ["docker", "volume", "rm"]:
                raise AssertionError(command)
            return ""
        with tempfile.TemporaryDirectory() as root, self.assertRaises(guard.Refused):
            stack.Stack(run=run, root=Path(root)).remove()


class Shape(unittest.TestCase):
    def test_only_the_rehearsal_makes_payments_and_a_switch_does_not_bring_the_traffic_back(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "build").mkdir()
            rehearsed = stack.Stack(run=lambda command, text=None: "", root=Path(root))
            rehearsed.shape()
            self.services(root)
            rehearsed.switch_on("banking-service", "BANKING_PREPARE_PAYOUTS")
            services = self.services(root)
            self.assertEqual(services["banking-service"]["environment"], {
                "BANKING_PAYOUT_ACCOUNTS": "false", "BANKING_PREPARE_PAYOUTS": "true", "BANKING_SIMULATE_PAYOUTS": "false",
                "BANKING_DELIVER_PAYOUT_EVIDENCE": "false"})

    def test_the_stack_starts_with_every_payout_switch_off_whatever_the_compose_file_holds(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "build").mkdir()
            rehearsed = stack.Stack(run=lambda command, text=None: "", root=Path(root))
            rehearsed.shape()
            services = self.services(root)
            self.assertEqual({name: services[name]["environment"] for name in stack.SWITCHES},
                             {name: dict.fromkeys(switches, "false") for name, switches in stack.SWITCHES.items()})
            rehearsed.switch_on("banking-service", "BANKING_PAYOUT_ACCOUNTS")
            rehearsed.switch_on("banking-service", "BANKING_PREPARE_PAYOUTS", "BANKING_SIMULATE_PAYOUTS")
            self.assertEqual(self.services(root)["banking-service"]["environment"], {
                "BANKING_PAYOUT_ACCOUNTS": "true", "BANKING_PREPARE_PAYOUTS": "true", "BANKING_SIMULATE_PAYOUTS": "true",
                "BANKING_DELIVER_PAYOUT_EVIDENCE": "false"})
            self.assertEqual(self.services(root)["money-service"]["environment"],
                             {"MONEY_PAYOUT_DISPATCH_GRANTS": "false", "PAYOUT_DECIDING_ROUNDS": "false"})

    def test_a_switch_the_stack_did_not_start_without_is_not_switched_on(self):
        with tempfile.TemporaryDirectory() as root:
            (Path(root) / "build").mkdir()
            rehearsed = stack.Stack(run=lambda command, text=None: "", root=Path(root))
            with self.assertRaises(SystemExit) as refused:
                rehearsed.switch_on("payment-service", "PAYMENT_PAYS_SOME_OTHER_WAY")
            self.assertIn("PAYMENT_PAYS_SOME_OTHER_WAY", str(refused.exception))

    def test_every_switch_the_compose_file_turns_on_for_a_service_of_the_payouts_is_one_the_stack_starts_without(self):
        services, name = {}, None
        for line in (stack.ROOT / stack.BASE).read_text().splitlines():
            if line.startswith("  ") and not line.startswith("   ") and line.endswith(":"):
                name = line.strip()[:-1]
            elif name in stack.SWITCHES and line.strip().endswith(': "true"'):
                services.setdefault(name, set()).add(line.strip().split(":")[0])
        self.assertEqual(services, {name: set(switches) for name, switches in stack.SWITCHES.items()})

    def services(self, root):
        services = json.loads((Path(root) / stack.SHAPE).read_text())["services"]
        self.assertEqual(services["traffic-generator"], {"deploy": {"replicas": 0}})
        self.assertEqual({name: services[name]["deploy"] for name in stack.TWICE},
                         {name: {"replicas": 2} for name in stack.TWICE})
        return services


class Clock(unittest.TestCase):
    def test_the_clock_is_the_one_of_the_tests(self):
        self.assertTrue(clock.INSTALL.name == "moved_clock.sql" and "tests/support" in clock.INSTALL.as_posix())
        self.assertIn("CREATE TABLE public.moved_clock", clock.INSTALL.read_text())
        self.assertEqual(set(clock.DATABASES), {"banking", "money", "payment"})

    def test_the_clock_only_moves_forward_and_by_one_amount(self):
        now = datetime(2027, 1, 4, 1, 0, tzinfo=timezone.utc)
        moved = clock.moved(timedelta(hours=1), now + timedelta(days=2), now)
        self.assertEqual(moved, timedelta(days=2))
        with self.assertRaises(guard.Refused):
            clock.moved(timedelta(days=3), now + timedelta(days=2), now)
        self.assertIn("WHERE by <", clock.move_statement(moved))
        self.assertNotIn("now()", clock.move_statement(moved).replace("pg_catalog.", ""))


class TheServicesOnTheClock(unittest.TestCase):
    def test_every_service_that_reads_a_moved_database_starts_again_after_the_clock_is_installed(self):
        done = []

        class Recorded:
            def switch_on(self, service, *_):
                done.append(service)

            def roll(self, *services):
                done.extend(services)

        step = batches.Batches(Recorded())
        step.every_instance = lambda *_: None
        step.stopped = lambda: {"stopped": True}
        with mock.patch.object(clock, "install", lambda _: done.append("clock")):
            step.switch_on_the_accounts()

        after = set(done[done.index("clock") + 1:])
        self.assertEqual({f"{database}-service" for database in clock.DATABASES} - after, set())
        self.assertLessEqual({"money-service-jobs", "payment-service-jobs"}, after)


class Limits(unittest.TestCase):
    def test_every_script_of_the_limits_reads_the_moved_clock_first(self):
        for script in limits.scripts("key"):
            with self.subTest(script=script.sql[:40]):
                guard.reads_the_moved_clock_first(script.sql)
        for sql in ("SELECT public.approve_payout_batch_limit('k');",
                    "SELECT 1; SELECT count(*) FROM public.moved_clock;",
                    "-- public.moved_clock\nSELECT public.approve_payout_batch_limit('k');",
                    "SELECT 'public.moved_clock'; SELECT public.approve_payout_batch_limit('k');"):
            with self.subTest(sql=sql), self.assertRaises(guard.Refused):
                guard.reads_the_moved_clock_first(sql)

    def test_the_two_logins_have_no_password_and_are_not_the_same(self):
        words = " ".join(script.sql for script in limits.scripts("key")).upper()
        self.assertNotIn("PASSWORD", words)
        self.assertNotEqual(limits.REQUESTER, limits.APPROVER)
        users = {script.user for script in limits.scripts("key")}
        self.assertLessEqual({limits.REQUESTER, limits.APPROVER}, users)

    def test_the_total_is_agreed_before_the_most_of_one_batch(self):
        asked = [script.sql for script in limits.scripts("key")
                 if "SELECT public.request_payout_batch_limit" in script.sql and not script.refused]
        self.assertIn("'TOTAL'", asked[0])
        self.assertIn("ARRAY[10000000, 10000000]", asked[0])
        self.assertIn("'DEFAULT'", asked[1])
        self.assertIn("ARRAY[1000000]", asked[1])

    def test_the_logins_are_closed_at_the_end(self):
        last = limits.scripts("key")[-1].sql
        for login in (limits.REQUESTER, limits.APPROVER):
            self.assertIn(f"ALTER ROLE {login} NOLOGIN", last)


class TheReconciliationsOfTheLedger(unittest.TestCase):
    def ledger(self, *runs):
        database = sqlite3.connect(":memory:")
        database.execute("CREATE TABLE ledger_reconciliation_run (outcome text, result text, started_at integer)")
        database.executemany("INSERT INTO ledger_reconciliation_run VALUES (?, ?, ?)",
                             [(*run, at) for at, run in enumerate(runs)])
        return (database.execute(batches.RECONCILIATIONS_THAT_DID_NOT_PASS).fetchone()[0],
                database.execute(batches.LAST_RECONCILIATION).fetchone()[0])

    def test_one_that_still_runs_is_no_failure_and_not_the_last_result(self):
        self.assertEqual(self.ledger(("COMPLETED", "PASS"), ("RUNNING", None)), (0, "PASS"))

    def test_one_that_ended_without_passing_is_counted(self):
        self.assertEqual(self.ledger(("COMPLETED", "FAIL"), ("FAILED", None), ("COMPLETED", "PASS"))[0], 2)
        self.assertEqual(self.ledger(("COMPLETED", "PASS"), ("COMPLETED", "FAIL"))[1], "FAIL")


if __name__ == "__main__":
    unittest.main()
