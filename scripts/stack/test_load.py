import unittest

from load import answers_not_taken, followed, unnamed_answers, highest_followed, offsets, outcome, percentile, render, saturated, summary


def sample(result="completed", seconds=0.2, done=1.0, late=0.0):
    return {"outcome": result, "seconds": seconds, "done": done, "late": late}


def step(rate, completed_rate, failed=0, unfinished=0, not_taken=0):
    return {"rate": rate, "completedRate": completed_rate, "failed": failed, "unfinished": unfinished, "notTaken": not_taken, "refused": {}, "p50": 0.1, "p95": 0.2, "p99": 0.3, "saturated": []}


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
