import io
import json
import os
import tempfile
import time
import unittest
from contextlib import redirect_stderr

import backend_shares


def repository(timings, tests=("slow", "slower", "quick", "middle")):
    root = tempfile.mkdtemp()
    os.makedirs(os.path.join(root, "scripts", "verify"))
    with open(os.path.join(root, "scripts", "verify", "backend-timings.json"), "w", encoding="utf-8") as file:
        file.write(timings if isinstance(timings, str) else json.dumps(timings))
    folder = os.path.join(root, "backend", "services", "one", "tests")
    os.makedirs(os.path.join(folder, "support"))
    for test in tests:
        open(os.path.join(folder, f"{test}.rs"), "w", encoding="utf-8").close()
    open(os.path.join(folder, "support", "mod.rs"), "w", encoding="utf-8").close()
    return root


TIMED = {"one": {"slower": 100, "slow": 60, "middle": 50, "quick": 20}}


def shares(root, count, crate="one"):
    return [backend_shares.targets(root, f"{share}/{count}", [crate]) for share in range(1, count + 1)]


class BackendSharesTest(unittest.TestCase):
    def test_the_shares_are_balanced_by_the_measured_time_and_the_first_runs_the_unit_tests(self):
        self.assertEqual(
            shares(repository(TIMED), 2),
            [
                ["--lib", "--bins", "--test", "slower", "--test", "quick"],
                ["--test", "slow", "--test", "middle"],
            ],
        )

    def test_every_binary_runs_in_one_share_and_none_in_two(self):
        root = repository(TIMED)
        for count in (1, 2, 3, 4):
            named = [arg for share in shares(root, count) for arg in share if arg not in ("--lib", "--bins", "--test")]
            self.assertEqual(sorted(named), ["middle", "quick", "slow", "slower"], count)

    def test_a_binary_without_a_measured_time_runs_in_the_share_with_the_least_time_and_is_named(self):
        root = repository(TIMED, tests=("slow", "slower", "quick", "middle", "new"))
        said = io.StringIO()
        with redirect_stderr(said):
            found = shares(root, 2)
        self.assertEqual(found[1], ["--test", "slow", "--test", "middle", "--test", "new"])
        self.assertIn("new has no measured time in scripts/verify/backend-timings.json", said.getvalue())

    def test_each_share_gets_one_unmeasured_binary_before_any_gets_another(self):
        measured = {"a": 100, "b": 80, "c": 70, "d": 40, "e": 30, "f": 10}
        root = repository({"one": measured}, tests=(*measured, "new5", "new2", "new4", "new1", "new3"))
        with redirect_stderr(io.StringIO()):
            found = shares(root, 4)
            self.assertEqual(found, shares(root, 4))
        self.assertEqual(found, [
            ["--lib", "--bins", "--test", "a", "--test", "new4"],
            ["--test", "b", "--test", "new2"],
            ["--test", "c", "--test", "f", "--test", "new3"],
            ["--test", "d", "--test", "e", "--test", "new1", "--test", "new5"],
        ])

    def test_a_measured_name_that_is_no_test_binary_of_the_crate_fails(self):
        root = repository({"one": {**TIMED["one"], "renamed": 5}})
        with self.assertRaisesRegex(backend_shares.Refused, "renamed has a measured time for one, and one has no tests/renamed.rs"):
            backend_shares.targets(root, "1/2", ["one"])

    def test_a_binary_measured_twice_fails(self):
        root = repository('{"one": {"slower": 100, "slow": 60, "middle": 50, "quick": 20, "slow": 70}}')
        with self.assertRaisesRegex(backend_shares.Refused, "slow is measured twice in scripts/verify/backend-timings.json"):
            backend_shares.targets(root, "1/2", ["one"])

    def test_a_time_that_is_not_a_number_of_seconds_fails(self):
        root = repository({"one": {**TIMED["one"], "slow": "a minute"}})
        with self.assertRaisesRegex(backend_shares.Refused, "the time of slow is no number of seconds"):
            backend_shares.targets(root, "1/2", ["one"])

    def test_a_share_of_a_crate_without_timings_fails(self):
        with self.assertRaisesRegex(backend_shares.Refused, "two has no timings in scripts/verify/backend-timings.json"):
            backend_shares.targets(repository(TIMED), "1/2", ["two"])

    def test_a_share_of_more_than_one_crate_fails(self):
        with self.assertRaisesRegex(backend_shares.Refused, "a share names one crate, not one two"):
            backend_shares.targets(repository(TIMED), "1/2", ["one", "two"])

    def test_a_share_that_is_not_k_of_n_fails(self):
        for share in ("first", "0/3", "4/3", "1/0", "1"):
            with self.assertRaisesRegex(backend_shares.Refused, f"{share} is no share, send k/n with k from 1 to n"):
                backend_shares.targets(repository(TIMED), share, ["one"])

    def test_more_shares_than_binaries_fails(self):
        with self.assertRaisesRegex(backend_shares.Refused, "one has 4 test binaries, too few for 5 shares"):
            backend_shares.targets(repository(TIMED), "1/5", ["one"])

    def test_binaries_measured_at_no_time_are_spread_and_no_share_is_left_empty(self):
        root = repository({"one": {"slow": 5, "quick": 0, "middle": 0}}, tests=("slow", "quick", "middle", "new"))
        with redirect_stderr(io.StringIO()):
            found = shares(root, 4)
        self.assertTrue(all(share for share in found))
        self.assertEqual([len([arg for arg in share if arg == "--test"]) for share in found], [1, 1, 1, 1])

    def test_the_timings_of_the_repository_name_test_binaries_of_its_crates(self):
        root = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
        with open(os.path.join(root, "scripts", "verify", "backend-timings.json"), encoding="utf-8") as file:
            timings = json.load(file)
        for crate in timings:
            said = io.StringIO()
            with redirect_stderr(said):
                self.assertTrue(all(shares(root, 3, crate)))
            self.assertEqual(
                [line for line in said.getvalue().splitlines() if "has no measured time" not in line],
                [],
            )


class BackendTimingsTest(unittest.TestCase):
    LOG = "\n".join(
        [
            "backend-tests\tRun\t2026-12-20T23:20:00.0000000Z      Running unittests src/lib.rs (target/debug/deps/one-1)",
            "backend-tests\tRun\t2026-12-20T23:20:01.5000000Z      Running tests/slow.rs (target/debug/deps/slow-2)",
            "backend-tests\tRun\t2026-12-20T23:21:02.4000000Z      Running tests/quick.rs (target/debug/deps/quick-3)",
            "backend-tests\tRun\t2026-12-20T23:21:12.6000000Z    Doc-tests one",
            "backend-tests\tRun\t2026-12-20T23:21:13.0000000Z test result: ok.",
        ]
    )

    OVERLAP = [
        "2026-12-22T04:42:22.5968857Z Running unittests src/main.rs",
        "2026-12-22T04:42:22.5970032Z Running tests/bank_balance.rs",
        "2026-12-22T04:42:22.5976382Z test result: ok. 0 passed; finished in 0.00s",
        "2026-12-22T04:48:40.2670000Z test result: ok. 187 passed; finished in 377.66s",
    ]

    def test_a_late_unit_result_does_not_time_the_first_integration_binary(self):
        self.assertEqual(backend_shares.measured("\n".join(self.OVERLAP)), {"bank_balance": 378})

    def test_a_truncated_run_does_not_give_a_binary_the_previous_result(self):
        self.assertEqual(backend_shares.measured("\n".join(self.OVERLAP[:-1])), {})

    def test_a_late_integration_result_and_doc_tests_keep_their_positions(self):
        lines = [
            "2026-12-22T04:42:22Z Running tests/first.rs",
            "2026-12-22T04:42:30Z Running tests/second.rs",
            "2026-12-22T04:42:30Z test result: ok. 1 passed; finished in 8.02s",
            "2026-12-22T04:42:31Z Doc-tests one",
            "2026-12-22T04:42:31Z test result: ok. 2 passed; finished in 0.98s",
            "2026-12-22T04:42:31Z test result: ok. 0 passed; finished in 0.00s",
        ]
        self.assertEqual(backend_shares.measured("\n".join(lines)), {"first": 8, "second": 1})

    def test_a_fast_binary_can_still_take_zero_seconds(self):
        log = "\n".join([self.OVERLAP[1], self.OVERLAP[2]])
        self.assertEqual(backend_shares.measured(log), {"bank_balance": 0})

    def test_an_incomplete_duration_among_full_results_keeps_the_old_times(self):
        log = "\n".join(self.OVERLAP).replace("finished in 0.00s", "")
        self.assertEqual(backend_shares.measured(log), {})

    def test_the_time_of_each_binary_is_read_from_the_log_of_a_job(self):
        self.assertEqual(backend_shares.measured(self.LOG), {"slow": 61, "quick": 10})

    def test_a_binary_that_ran_last_is_measured_to_its_result_and_not_to_the_cleanup_of_the_job(self):
        log = "\n".join(
            self.LOG.splitlines()[:3]
            + [
                "backend-tests\tRun\t2026-12-20T23:21:13.0000000Z test result: ok. 3 passed",
                "backend-tests\tPost Run\t2026-12-20T23:23:00.0000000Z Post job cleanup.",
            ]
        )
        self.assertEqual(backend_shares.measured(log), {"slow": 61, "quick": 11})

    def test_the_times_of_the_log_are_read_as_utc_whatever_the_zone_of_the_machine(self):
        log = "\n".join(
            [
                "backend-tests\tRun\t2026-03-08T02:59:50.0000000Z      Running tests/slow.rs (target/debug/deps/slow-2)",
                "backend-tests\tRun\t2026-03-08T03:00:10.0000000Z test result: ok. 3 passed",
            ]
        )
        zone = os.environ.get("TZ")
        os.environ["TZ"] = "America/New_York"
        time.tzset()
        try:
            self.assertEqual(backend_shares.measured(log), {"slow": 20})
        finally:
            if zone is None:
                del os.environ["TZ"]
            else:
                os.environ["TZ"] = zone
            time.tzset()

    def test_a_refresh_keeps_the_time_of_a_binary_no_log_ran(self):
        root = repository(TIMED)
        log = os.path.join(root, "share.log")
        with open(log, "w", encoding="utf-8") as file:
            file.write(self.LOG)
        with redirect_stderr(io.StringIO()):
            backend_shares.measure(root, "one", [log])
        with open(os.path.join(root, "scripts", "verify", "backend-timings.json"), encoding="utf-8") as file:
            self.assertEqual(json.load(file), {"one": {"slower": 100, "slow": 61, "middle": 50, "quick": 10}})


if __name__ == "__main__":
    unittest.main()
