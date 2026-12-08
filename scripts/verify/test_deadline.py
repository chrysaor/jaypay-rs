import os
import subprocess
import sys
import time
import unittest

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
DEADLINE = os.path.join(SCRIPTS, "deadline.py")


def run(seconds, *command):
    return subprocess.run(
        [sys.executable, DEADLINE, str(seconds), *command],
        capture_output=True,
        text=True,
        timeout=60,
    )


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True


class DeadlineTest(unittest.TestCase):
    def test_passes_the_exit_code_and_the_output_of_a_command_that_ends_in_time(self):
        ended = run(30, "sh", "-c", "echo out; echo err >&2; exit 3")

        self.assertEqual(ended.returncode, 3)
        self.assertEqual(ended.stdout, "out\n")
        self.assertEqual(ended.stderr, "err\n")

    def test_fails_and_names_the_command_that_is_still_running_at_the_deadline(self):
        started = time.monotonic()
        hung = run(1, "sleep", "600")

        self.assertEqual(hung.returncode, 124)
        self.assertIn("sleep 600", hung.stderr)
        self.assertIn("1 seconds", hung.stderr)
        self.assertLess(time.monotonic() - started, 30)

    def test_stops_what_the_command_started_too(self):
        hung = run(1, "sh", "-c", "sleep 600 & echo $!; wait")

        child = int(hung.stdout.strip())
        self.assertEqual(hung.returncode, 124)
        for _ in range(50):
            if not alive(child):
                break
            time.sleep(0.1)
        self.assertFalse(alive(child))

    def test_refuses_a_deadline_that_is_not_a_positive_number_of_seconds(self):
        for seconds in ("0", "-5", "soon"):
            refused = run(seconds, "true")

            self.assertEqual(refused.returncode, 2, seconds)
            self.assertIn("seconds", refused.stderr)


if __name__ == "__main__":
    unittest.main()
