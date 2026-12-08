import unittest

import merge_when_checks_pass as subject


def checks(*buckets):
    return [{"name": f"check-{index}", "bucket": bucket} for index, bucket in enumerate(buckets)]


class Recorder:
    def __init__(self, rounds):
        self.rounds = list(rounds)
        self.merged = False
        self.slept = 0

    def read(self):
        return self.rounds.pop(0) if len(self.rounds) > 1 else self.rounds[0]

    def merge(self):
        self.merged = True

    def sleep(self, _seconds):
        self.slept += 1


def run(recorder, own="enable", attempts=5):
    return subject.merge_when_checks_pass(recorder.read, recorder.merge, recorder.sleep, own, attempts)


class MergeWhenChecksPassTest(unittest.TestCase):
    def test_it_merges_when_every_other_check_passed_or_was_skipped(self):
        recorder = Recorder([checks("pass", "skipping", "pass")])
        self.assertEqual(run(recorder), 0)
        self.assertTrue(recorder.merged)

    def test_it_does_not_merge_when_a_check_failed(self):
        recorder = Recorder([checks("pass", "fail")])
        self.assertEqual(run(recorder), 1)
        self.assertFalse(recorder.merged)

    def test_it_does_not_merge_when_a_check_was_cancelled(self):
        recorder = Recorder([checks("pass", "cancel")])
        self.assertEqual(run(recorder), 1)
        self.assertFalse(recorder.merged)

    def test_it_waits_while_a_check_runs_and_merges_once_it_passed(self):
        recorder = Recorder([checks("pass", "pending"), checks("pass", "pending"), checks("pass", "pass")])
        self.assertEqual(run(recorder), 0)
        self.assertTrue(recorder.merged)
        self.assertEqual(recorder.slept, 2)

    def test_it_stops_at_the_first_failure_while_other_checks_still_run(self):
        recorder = Recorder([checks("pending", "fail")])
        self.assertEqual(run(recorder), 1)
        self.assertEqual(recorder.slept, 0)

    def test_it_does_not_merge_when_a_check_never_finishes(self):
        recorder = Recorder([checks("pass", "pending")])
        self.assertEqual(run(recorder, attempts=3), 1)
        self.assertFalse(recorder.merged)

    def test_it_waits_while_no_other_check_has_been_reported(self):
        own = [{"name": "enable", "bucket": "pending"}]
        recorder = Recorder([own, own + checks("pass")])
        self.assertEqual(run(recorder), 0)
        self.assertEqual(recorder.slept, 1)

    def test_it_does_not_merge_when_no_other_check_is_ever_reported(self):
        recorder = Recorder([[{"name": "enable", "bucket": "pending"}]])
        self.assertEqual(run(recorder, attempts=3), 1)
        self.assertFalse(recorder.merged)

    def test_its_own_pending_job_does_not_keep_it_waiting(self):
        recorder = Recorder([[{"name": "enable", "bucket": "pending"}] + checks("pass")])
        self.assertEqual(run(recorder), 0)
        self.assertEqual(recorder.slept, 0)

    def test_it_does_not_merge_on_a_state_it_does_not_know(self):
        recorder = Recorder([checks("pass", "surprise")])
        self.assertEqual(run(recorder), 1)
        self.assertFalse(recorder.merged)


if __name__ == "__main__":
    unittest.main()
