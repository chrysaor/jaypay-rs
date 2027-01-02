import secrets
import unittest
from unittest import mock

import load
import traffic as base

from load import answers_not_taken, followed, unnamed_answers, highest_followed, offsets, outcome, percentile, render, saturated, summary


def sample(result="completed", seconds=0.2, done=1.0, late=0.0):
    return {"outcome": result, "seconds": seconds, "done": done, "late": late}


def step(rate, completed_rate, failed=0, unfinished=0, not_taken=0):
    return {"rate": rate, "completedRate": completed_rate, "failed": failed, "unfinished": unfinished, "notTaken": not_taken, "refused": {}, "p50": 0.1, "p95": 0.2, "p99": 0.3, "saturated": []}


class FakeDocker:
    def __init__(self):
        self.commands = []

    def __call__(self, command, **_):
        self.commands.append(command)
        said = mock.Mock(returncode=0, stderr="")
        said.stdout = ""
        if command[:2] == ["docker", "compose"]:
            said.stdout = "postgres-id\n" if command[-2:] == ["-q", "postgres"] else "jaypay-wallet-service-1\njaypay-postgres-1\njaypay-kafka-1\n"
        elif command[1] == "exec":
            said.stdout = "low 0\noom_kill 1\n" if self.commands.count(command) > 1 and command[2] == "jaypay-wallet-service-1" else "low 0\noom_kill 0\n"
        elif "{{.RestartCount}}" in command:
            said.stdout = "0\n"
        elif "{{.Config.Image}}" in command:
            said.stdout = "postgres:18\n"
        elif "{{.Id}}" in command:
            said.stdout = f"id-of-{command[-1]}\n"
        elif "{{.NCPU}}" in command:
            said.stdout = "4\n"
        elif "{{.HostConfig.NanoCpus}}" in command:
            said.stdout = "500000000\n" if command[-1] == "jaypay-wallet-service-1" else "0\n"
        return said


class ArgumentsTest(unittest.TestCase):
    def test_the_traffic_starts_with_the_arguments_of_a_load_run(self):
        args = load.arguments([])
        args.env = {f"{account}_{of}": secrets.token_hex(8) for _, account in base.DESKS.values() for of in ("USERNAME", "PASSWORD")}
        config = mock.Mock(seed=7)

        self.assertEqual(str(base.Traffic(config, args).zone), "Asia/Tokyo")


class ComposeTest(unittest.TestCase):
    def test_a_step_on_compose_watches_the_containers_of_the_project_and_reports_them_as_before(self):
        docker = FakeDocker()
        with mock.patch.object(load.subprocess, "run", docker):
            watch = load.Compose("compose.yaml").watch()
            watch.sampled.busiest = {"jaypay-wallet-service-1": 48.2, "jaypay-postgres-1": 150.0, "another-1": 99.0}
            watch.sampled.fullest = {"jaypay-wallet-service-1": 96.5}
            found = watch.containers()
        self.assertEqual(watch.ids, {"id-of-jaypay-wallet-service-1": "jaypay-wallet-service-1", "id-of-jaypay-postgres-1": "jaypay-postgres-1"})
        session = watch.activity.command[8].removeprefix("dbname=postgres application_name=")
        self.assertRegex(session, r"^jaypay-load-\d+-[0-9a-f]{12}$")
        self.assertEqual(watch.activity.command, ["docker", "exec", "-i", "postgres-id", "psql", "-U", "jaypay", "-d", f"dbname=postgres application_name={session}", "-v", "ON_ERROR_STOP=1", "-tA", "-F", "\t"])
        self.assertEqual(watch.activity.removed, ["docker", "exec", "-i", "postgres-id", "psql", "-U", "jaypay", "-d", "postgres", "-tA", "-c", f"SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = '{session}' AND pid <> pg_backend_pid()"])
        self.assertEqual(watch.machine.command[-3:], ["probe", "id-of-jaypay-wallet-service-1", "id-of-jaypay-postgres-1"])
        self.assertEqual(found, {
            "jaypay-wallet-service-1": {"cpu": 48.2, "cores": 0.5, "memory": 96.5, "killed": True},
            "jaypay-postgres-1": {"cpu": 150.0, "cores": 4.0, "memory": 0.0, "killed": False},
        })
        self.assertEqual(watch.also(0, 60), {})

    def test_the_rows_of_compose_are_read_by_psql_in_the_container_of_postgres(self):
        docker = FakeDocker()
        with mock.patch.object(load.subprocess, "run", docker):
            load.Compose("compose.yaml").rows("money", "SELECT 1")
        self.assertEqual(docker.commands, [["docker", "compose", "-f", "compose.yaml", "ps", "-q", "postgres"], ["docker", "exec", "postgres-id", "psql", "-U", "jaypay", "-d", "money", "-tA", "-F", "\t", "-c", "SELECT 1"]])

    def test_the_ledger_is_read_after_the_load_and_not_shared_from_before_it(self):
        asked = mock.Mock()
        load.Compose("compose.yaml").ledger(asked)
        asked.internal.assert_called_once_with("/ledger/reconciliation?freshness=strict")


class LoadTest(unittest.TestCase):
    def test_a_percentile_is_the_smallest_value_that_covers_its_share(self):
        values = [0.4, 0.1, 0.3, 0.2]
        self.assertEqual(percentile(values, 0.5), 0.2)
        self.assertEqual(percentile(values, 0.95), 0.4)
        self.assertEqual(percentile([7], 0.99), 7)
        self.assertIsNone(percentile([], 0.5))

    def test_requests_start_at_even_intervals_for_the_whole_step(self):
        self.assertEqual(offsets(2, 2), [0.0, 0.5, 1.0, 1.5])
        self.assertEqual(len(offsets(0.5, 10)), 5)

    def test_a_state_is_completed_open_or_failed_for_its_flow(self):
        self.assertEqual(outcome("top_up", "SUCCEEDED"), "completed")
        self.assertEqual(outcome("top_up", "PENDING"), "unfinished")
        self.assertEqual(outcome("top_up", None), "notTaken")
        self.assertEqual(outcome("top_up", "FAILED"), "failed")
        self.assertEqual(outcome("payment", "PAID"), "completed")
        self.assertEqual(outcome("remittance", "DEBITED"), "unfinished")
        self.assertEqual(outcome("remittance", "REFUSED"), "failed")

    def test_the_summary_counts_what_completed_within_the_step_and_what_did_not(self):
        samples = [sample(seconds=0.1, done=1), sample(seconds=0.3, done=9), sample(seconds=5, done=12, late=0.25), sample("failed", None, None), sample("unfinished", None, None), sample("notTaken", None, None), sample("notTaken", None, None)]
        found = summary(0.5, 10, samples)
        self.assertEqual(found["offered"], 7)
        self.assertEqual(found["completed"], 3)
        self.assertEqual(found["completedRate"], 0.2)
        self.assertEqual((found["p50"], found["p95"], found["p99"]), (0.3, 5, 5))
        self.assertEqual((found["failed"], found["unfinished"], found["notTaken"], found["sentLate"]), (1, 1, 2, 0.25))

    def test_a_step_is_followed_when_nearly_all_completed_in_time_and_none_failed_or_stayed_open(self):
        self.assertTrue(followed(step(10, 9.5)))
        self.assertFalse(followed(step(10, 9.4)))
        self.assertFalse(followed(step(10, 10, failed=1)))
        self.assertFalse(followed(step(10, 10, unfinished=1)))
        self.assertFalse(followed(step(10, 10, not_taken=1)))

    def test_a_top_up_without_a_record_is_counted_under_the_answer_its_request_got(self):
        self.assertEqual(answers_not_taken(["DATABASE_BUSY", "SERVICE_BUSY", "DATABASE_BUSY", None]), {"DATABASE_BUSY": 2, "SERVICE_BUSY": 1, "no answer": 1})

    def test_an_answer_without_a_name_is_counted_under_its_call_its_status_and_its_code(self):
        answers = [
            {"call": "the top-up", "status": 503, "body": '{"code": "DATABASE_BUSY", "message": "x"}'},
            {"call": "the top-up", "status": 503, "body": '{"code": "DATABASE_BUSY", "message": "y"}'},
            {"call": "the top-up", "status": 504, "body": "upstream request timeout"},
            {"call": "the top-up", "status": None, "body": None},
        ]
        self.assertEqual(unnamed_answers(answers), {"the top-up: 503 DATABASE_BUSY": 2, "the top-up: 504 upstream request timeout": 1, "the top-up: None": 1})

    def test_the_report_names_a_step_whose_requests_the_gateway_limited_and_the_tool_sent_again(self):
        steps = [{**step(6, 6), "throttled": 0}, {**step(10, 4.65), "throttled": 37}]
        text = render({"run": "r1", "scenario": "top_up", "machine": "a machine", "steps": steps, "highestFollowed": 6, "money": {"ok": True, "detail": "difference 0"}})
        self.assertIn("at 10 a second: the gateway answered 429 to 37 requests, which waited and were sent again, so the step was not sent at its rate", text)
        self.assertNotIn("at 6 a second", text)

    def test_the_report_names_the_answers_of_the_requests_that_were_not_taken(self):
        report = {"run": "r1", "scenario": "top_up", "machine": "a machine", "steps": [{**step(160, 158.9, not_taken=64), "refused": {"DATABASE_BUSY": 64}, "unnamed": {"the top-up: 504": 3}}], "highestFollowed": None, "money": {"ok": True, "detail": "difference 0"}}
        text = render(report)
        self.assertIn("not taken", text.splitlines()[1])
        self.assertIn("at 160 a second: 64 answered DATABASE_BUSY", text)
        self.assertIn("at 160 a second: 3 answers of the top-up: 504", text)

    def test_the_highest_rate_followed_is_the_last_before_the_first_that_is_not(self):
        self.assertEqual(highest_followed([step(2, 2), step(5, 5), step(10, 6), step(20, 20)])["rate"], 5)
        self.assertIsNone(highest_followed([step(2, 1)]))

    def test_a_pool_with_callers_waiting_or_a_busy_cpu_is_named(self):
        found = saturated(
            {
                "pools": {"money-service": {"pending": 3, "timeouts": 0, "max": 10}, "banking-service": {"pending": 1, "timeouts": 0, "max": 10}},
                "containers": {"jaypay-postgres-1": {"cpu": 380.0, "cores": 4.0}, "jaypay-kafka-1": {"cpu": 30.0, "cores": 4.0}},
                "outbox": 40,
            },
            10,
        )
        self.assertEqual(len(found), 2)
        self.assertIn("the connection pool of money-service", found[0])
        self.assertIn("the CPU of jaypay-postgres-1", found[1])

    def test_a_container_at_its_memory_limit_or_with_a_killed_process_is_named(self):
        found = saturated({"containers": {"jaypay-postgres-1": {"cpu": 40.0, "cores": 4.0, "memory": 96.0, "killed": True}, "jaypay-kafka-1": {"cpu": 30.0, "cores": 4.0, "memory": 60.0, "killed": False}}}, 10)
        self.assertEqual(len(found), 1)
        self.assertIn("the memory limit of jaypay-postgres-1: 96% of it used, and a process of it was killed or it started again", found[0])

    def test_a_backlog_of_more_than_five_seconds_of_requests_names_the_senders_of_the_outbox(self):
        idle = {"pools": {"money-service": {"pending": 0, "timeouts": 0, "max": 10}}, "containers": {"jaypay-postgres-1": {"cpu": 40.0, "cores": 4.0}}}
        self.assertIn("the senders of the outbox", saturated({**idle, "outbox": 50}, 10)[0])
        self.assertEqual(saturated({**idle, "outbox": 49}, 10), [])

    def test_a_transaction_open_for_thirty_seconds_is_named(self):
        idle = {"pools": {}, "containers": {}, "outbox": 0}
        found = saturated({**idle, "oldestTransaction": {"money-service": 41.5, "payment-service": 29.9}}, 10)
        self.assertEqual(found, ["a transaction in the database of money-service was open for 41.5 seconds, so dead rows stayed"])

    def test_the_report_shows_each_step_and_the_highest_rate_followed(self):
        report = {
            "run": "r1",
            "scenario": "top_up",
            "machine": "a machine",
            "steps": [step(2, 2), {**step(5, 3.1, unfinished=4), "saturated": ["the CPU of jaypay-postgres-1: 390% of 4 cores"]}],
            "highestFollowed": 2,
            "money": {"ok": True, "detail": "difference 0"},
        }
        text = render(report)
        self.assertIn("highest rate followed: 2 a second", text)
        self.assertIn("at 5 a second: the CPU of jaypay-postgres-1", text)
        self.assertIn("the wallets and the ledger agree", text)


if __name__ == "__main__":
    unittest.main()
