import os
import stat
import subprocess
import tempfile
import unittest

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
IMAGE = "registry.example/tool:1@sha256:0000"

FAKE_DOCKER = """#!/usr/bin/env bash
echo "$*" >>"$CALLS"
case "$1 $2" in
  "image inspect") [ -f "$PRESENT" ] ;;
  "pull --quiet")
    pulls=$(grep -c '^pull' "$CALLS")
    if [ "$pulls" -gt "$REFUSED" ]; then touch "$PRESENT"; else echo "429 Too Many Requests" >&2; exit 1; fi ;;
  *) exit 2 ;;
esac
"""


class PullImageTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = folder.name
        docker = os.path.join(self.folder, "docker")
        with open(docker, "w") as file:
            file.write(FAKE_DOCKER)
        os.chmod(docker, os.stat(docker).st_mode | stat.S_IEXEC)
        self.calls = os.path.join(self.folder, "calls")
        self.present = os.path.join(self.folder, "present")
        open(self.calls, "w").close()

    def pull(self, refused):
        environment = dict(
            os.environ,
            PATH=self.folder + os.pathsep + os.environ["PATH"],
            CALLS=self.calls,
            PRESENT=self.present,
            REFUSED=str(refused),
            PULL_RETRY_SECONDS="0",
        )
        return subprocess.run(
            ["bash", os.path.join(SCRIPTS, "pull-image.sh"), IMAGE], env=environment, capture_output=True, text=True
        )

    def pulls(self):
        with open(self.calls) as file:
            return [line for line in file.read().splitlines() if line.startswith("pull")]

    def test_an_image_that_is_present_is_not_pulled(self):
        open(self.present, "w").close()

        self.assertEqual(self.pull(refused=0).returncode, 0)
        self.assertEqual(self.pulls(), [])

    def test_a_missing_image_is_pulled_once_when_the_registry_answers(self):
        self.assertEqual(self.pull(refused=0).returncode, 0)
        self.assertEqual(self.pulls(), [f"pull --quiet {IMAGE}"])

    def test_a_pull_the_registry_refused_twice_is_tried_a_third_time(self):
        self.assertEqual(self.pull(refused=2).returncode, 0)
        self.assertEqual(len(self.pulls()), 3)

    def test_a_registry_that_keeps_refusing_fails_after_four_pulls_and_shows_its_answer(self):
        result = self.pull(refused=99)

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.pulls()), 4)
        self.assertIn("429 Too Many Requests", result.stderr)


if __name__ == "__main__":
    unittest.main()
