import unittest
from unittest import mock

import samples
from samples import activity, activity_samples, around, busiest, difference, falls, gaps, highest, machine_samples, probed, told, watched_machine


class FakeProcess:
    def __init__(self, command, calls):
        self.command = command
        self.calls = calls
        self.stdin = mock.Mock()
        self.stdout = iter(())
        calls.append(("started", command))

    def kill(self):
        self.calls.append(("killed", self.command))

    def wait(self, timeout=None):
        return -9


class FakeDocker:
    def __init__(self):
        self.calls = []

    def popen(self, command, **_):
        return FakeProcess(command, self.calls)

    def run(self, command, **_):
        self.calls.append(("ran", command))
        return mock.Mock(returncode=0)

    def __enter__(self):
        self.patches = [mock.patch.object(samples.subprocess, "Popen", self.popen), mock.patch.object(samples.subprocess, "run", self.run)]
        for patch in self.patches:
            patch.start()
        return self

    def __exit__(self, *_):
        for patch in self.patches:
            patch.stop()

    def probe_names(self):
        return [command[command.index("--name") + 1] for kind, command in self.calls if kind == "started" and "--name" in command]

    def removed(self):
        return [command[3] for kind, command in self.calls if kind == "ran" and command[:3] == ["docker", "rm", "-f"]]


class SamplesTest(unittest.TestCase):
    def test_a_line_of_the_activity_is_read_and_another_line_is_not(self):
        self.assertEqual(activity("money\tactive\tIO:WalSync\t3\t0.412"), {"database": "money", "state": "active", "wait": "IO:WalSync", "count": 3, "oldest": 0.412})
        self.assertIsNone(activity("Mon Dec 11 01:00:00 2026 (every 0.25s)"))
        self.assertIsNone(activity("money\tactive\t\tmany\t0"))

    def test_the_samples_of_the_activity_start_at_each_tick(self):
        lines = [(10.0, "money\tidle\t\t2\t0"), (10.2, "tick\t\t\t1\t0"), (10.2, "money\tactive\tLock:tuple\t1\t0.5"), (10.45, "tick\t\t\t1\t0")]
        found = activity_samples(lines, 10)
        self.assertEqual([sample["at"] for sample in found], [0.2, 0.45])
        self.assertEqual(found[0]["rows"][0]["wait"], "Lock:tuple")
        self.assertEqual(found[1]["rows"], [])

    def test_a_line_of_the_probe_is_the_pressure_or_the_memory_of_a_container(self):
        self.assertEqual(probed("P 10 4 20 3 1"), ("pressure", {"ioSome": 10, "ioFull": 4, "cpuSome": 20, "memorySome": 3, "memoryFull": 1}))
        self.assertEqual(probed("M abc 100 60 30 8 2 120 1 0 "), ("abc", {"current": 100, "anon": 60, "file": 30, "kernel": 8, "sock": 2, "peak": 120, "max": 1, "oomKill": 0}))
        self.assertIsNone(probed("M abc 100"))
        self.assertIsNone(probed(""))

    def test_the_lines_of_the_probe_are_sorted_by_container_and_timed_from_the_start_of_the_step(self):
        lines = [(5.0, "P 10 4 20 3 1"), (5.0, "M abc 100 60 30 8 2 120 0 0"), (5.0, "M other 1 1 1 1 1 1 0 0"), (5.25, "M abc 110 70 30 8 2 120 0 0")]
        pressure, memory = machine_samples(lines, 4, {"abc": "money-service"})
        self.assertEqual(pressure[0]["at"], 1.0)
        self.assertEqual([sample["current"] for sample in memory["money-service"]], [100, 110])

    def test_a_gap_is_a_second_or_more_between_two_samples(self):
        self.assertEqual(gaps([0.0, 0.25, 0.5, 5.75, 6.0, 6.99]), [{"from": 0.5, "seconds": 5.25}])
        self.assertEqual(gaps([]), [])

    def test_a_fall_is_a_run_of_seconds_in_which_fewer_than_half_completed(self):
        done = [second + part / 10 for second in (0, 1, 5) for part in range(10)] + [2.5, 6.1, 6.2]
        self.assertEqual(falls(done, 10, 7), [{"from": 2, "seconds": 3, "completed": [1, 0, 0]}, {"from": 6, "seconds": 1, "completed": [2]}])
        self.assertEqual(falls([second + 0.5 for second in range(3) for _ in range(6)], 10, 3), [])

    def test_the_samples_kept_are_those_within_five_seconds_of_the_fall(self):
        samples = [{"at": at} for at in (0, 4.9, 5, 12, 18, 18.1)]
        self.assertEqual([sample["at"] for sample in around(samples, 10, 3)], [5, 12, 18])

    def test_the_difference_is_taken_of_the_values_both_have(self):
        self.assertEqual(difference({"a": 1, "b": 2.5}, {"a": 4, "b": 3, "c": 9}), {"a": 3, "b": 0.5})

    def test_the_busiest_names_what_the_connections_did_most_and_leaves_out_the_idle_ones(self):
        samples = [{"rows": [{"database": "money", "state": "active", "wait": "IO:WalSync", "count": 4}, {"database": "money", "state": "idle", "wait": "Client:ClientRead", "count": 6}]}, {"rows": [{"database": "money", "state": "active", "wait": "IO:WalSync", "count": 2}, {"database": "money", "state": "active", "wait": "", "count": 1}]}]
        self.assertEqual(busiest(samples), {"money active IO:WalSync": 6, "money active running": 1})

    def test_the_highest_memory_is_the_sample_with_the_most_and_the_kills_are_those_of_the_step(self):
        samples = [{"at": 0, "current": 10, "anon": 6, "file": 2, "kernel": 1, "sock": 1, "peak": 40, "max": 2, "oomKill": 1}, {"at": 1, "current": 30, "anon": 22, "file": 2, "kernel": 3, "sock": 3, "peak": 44, "max": 5, "oomKill": 2}, {"at": 2, "current": 12, "anon": 8, "file": 2, "kernel": 1, "sock": 1, "peak": 44, "max": 5, "oomKill": 2}]
        found = highest(samples)
        self.assertEqual((found["at"], found["current"], found["anon"], found["peak"], found["max"], found["oomKill"]), (1, 30, 22, 44, 3, 1))
        self.assertEqual(highest([]), {})

    def test_the_report_names_the_second_of_a_fall_a_silent_database_and_a_kill_at_the_limit(self):
        step = {
            "rate": 160,
            "falls": [{"from": 45, "seconds": 5, "completed": [30, 0, 0, 0, 12]}],
            "samples": {
                "postgresSilent": [{"from": 45.1, "seconds": 5.2}],
                "memory": {"jaypay-money-service-1": {"peak": 67108864, "anon": 52428800, "file": 1048576, "kernel": 6291456, "sock": 4194304, "max": 3, "oomKill": 1}, "jaypay-banking-service-1": {"peak": 1, "max": 0, "oomKill": 0}},
            },
        }
        found = told(step)
        self.assertEqual(found[0], "at 160 a second: from second 45 for 5 seconds fewer than half completed, 0 in the lowest second")
        self.assertEqual(found[1], "at 160 a second: PostgreSQL gave no sample from second 45.1 for 5.2 seconds")
        self.assertIn("the memory of jaypay-money-service-1 reached its limit 3 times and the kernel killed 1, peak 64.0 MiB, of it anon 50.0", found[2])
        self.assertEqual(len(found), 3)
        self.assertEqual(told({"rate": 5}), [])


class ProbeContainerTest(unittest.TestCase):
    def test_the_probe_container_is_named_and_removed_after_its_client_is_killed(self):
        with FakeDocker() as docker:
            with watched_machine("postgres:18", ["abc"]):
                pass
        names = docker.probe_names()
        self.assertEqual(len(names), 1)
        self.assertEqual(docker.removed(), names)
        kinds = [kind for kind, _ in docker.calls]
        self.assertLess(kinds.index("killed"), kinds.index("ran"))

    def test_the_probe_container_is_removed_when_the_measurement_fails_or_is_stopped(self):
        for stopped in (RuntimeError("the step failed"), KeyboardInterrupt()):
            with self.subTest(stopped=type(stopped).__name__), FakeDocker() as docker:
                with self.assertRaises(type(stopped)):
                    with watched_machine("postgres:18", ["abc"]):
                        raise stopped
                names = docker.probe_names()
                self.assertEqual(len(names), 1)
                self.assertEqual(docker.removed(), names)

    def test_two_probes_running_at_once_get_different_names(self):
        with FakeDocker() as docker:
            with watched_machine("postgres:18", ["abc"]), watched_machine("postgres:18", ["abc"]):
                pass
        names = docker.probe_names()
        self.assertEqual(len(set(names)), 2)
        self.assertEqual(sorted(docker.removed()), sorted(names))


if __name__ == "__main__":
    unittest.main()
