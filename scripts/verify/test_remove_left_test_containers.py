import os
import stat
import subprocess
import tempfile
import unittest

SCRIPTS = os.path.dirname(os.path.abspath(__file__))

FAKE_DOCKER = """#!/usr/bin/env bash
echo "$*" >>"$CALLS"
case "$1" in
  ps) printf '%s' "$LEFT" ;;
  rm) ;;
  *) exit 2 ;;
esac
"""

FAKE_PGREP = """#!/usr/bin/env bash
echo "$*" >>"$ASKED"
[ "$TEST_RUN" = going ]
"""


class RemoveLeftTestContainersTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        for name, text in (("docker", FAKE_DOCKER), ("pgrep", FAKE_PGREP)):
            path = os.path.join(self.folder, name)
            with open(path, "w") as file:
                file.write(text)
            os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
        self.calls = os.path.join(self.folder, "calls")
        self.asked = os.path.join(self.folder, "asked")
        open(self.calls, "w").close()
        open(self.asked, "w").close()

    def remove(self, left, test_run):
        environment = dict(
            os.environ,
            PATH=self.folder + os.pathsep + os.environ["PATH"],
            CALLS=self.calls,
            ASKED=self.asked,
            LEFT=left,
            TEST_RUN=test_run,
        )
        result = subprocess.run(
            ["bash", os.path.join(SCRIPTS, "remove-left-test-containers.sh")],
            env=environment, capture_output=True, text=True, check=False,
        )
        with open(self.calls) as file:
            return result, file.read().splitlines()

    def test_removes_the_containers_of_testcontainers_when_no_test_runs(self):
        result, calls = self.remove("first\nsecond\n", "over")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(calls, [
            "ps --all --quiet --filter label=org.testcontainers.managed-by=testcontainers",
            "rm --force --volumes first second",
        ])
        self.assertIn("removed 2 test containers that an earlier run left behind", result.stderr)

    def test_leaves_them_while_a_test_run_is_going(self):
        result, calls = self.remove("first\n", "going")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(calls), 1)
        self.assertIn("1 test containers stay, because a test run is going", result.stderr)

    def test_asks_for_cargo_test_and_for_what_cargo_built(self):
        self.remove("first\n", "over")

        with open(self.asked) as file:
            pattern = file.read().splitlines()[0].removeprefix("-f ")
        for running in (
            "cargo test --locked --workspace",
            "/home/me/.cargo/bin/cargo test",
            "/checkout/backend/target/debug/deps/consumer-0123456789abcdef",
            "/checkout/backend/target/debug/build/jaypay-common/0123456789abcdef/out/consumer-0123456789abcdef",
            "/checkout/backend/target/release/deps/ledger-0123456789abcdef",
        ):
            self.assertRegex(running, pattern)
        for other in (
            "cargo build --release",
            "/usr/bin/target/consumer",
            "docker compose up",
            "/bin/zsh -c until ! pgrep -f 'cargo test -q'; do sleep 5; done",
            "tail -f /checkout/backend/target/debug/deps/consumer.log",
        ):
            self.assertNotRegex(other, pattern)

    def test_does_nothing_when_no_container_is_left(self):
        result, calls = self.remove("", "over")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(calls), 1)
        self.assertEqual(result.stderr, "")

    def test_fails_when_docker_does_not_remove_them(self):
        docker = os.path.join(self.folder, "docker")
        with open(docker, "w") as file:
            file.write(FAKE_DOCKER.replace("rm) ;;", "rm) echo refused >&2; exit 1 ;;"))

        result, _ = self.remove("first\n", "over")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("refused", result.stderr)


if __name__ == "__main__":
    unittest.main()
