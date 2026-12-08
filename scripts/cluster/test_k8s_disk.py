import os
import pathlib
import stat
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]

DOCKER = """#!/usr/bin/env bash
echo "$*" >>"$FAKE_STATE/calls"
printf ' 1G-blocks\\n%s\\n' "$FAKE_FREE_GIB"
"""


class DockerDisk(unittest.TestCase):
    def run_step(self, free):
        with tempfile.TemporaryDirectory() as work:
            docker = pathlib.Path(work) / "docker"
            docker.write_text(DOCKER)
            docker.chmod(docker.stat().st_mode | stat.S_IEXEC)
            env = dict(os.environ, PATH=f"{work}:{os.environ['PATH']}", FAKE_STATE=work, FAKE_FREE_GIB=free)
            result = subprocess.run([str(ROOT / "scripts" / "cluster" / "k8s.sh"), "docker-disk"],
                                    capture_output=True, text=True, env=env, timeout=60)
            return result, (pathlib.Path(work) / "calls").read_text()

    def test_a_disk_with_room_for_the_cluster_passes(self):
        result, calls = self.run_step("       12")

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--entrypoint df", calls)

    def test_a_disk_without_room_for_the_cluster_stops_with_the_space_left_and_the_space_needed(self):
        result, _ = self.run_step("        5")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Docker has 5 GiB of disk left", result.stderr)
        self.assertIn("needs 12", result.stderr)
        self.assertIn("docker image prune", result.stderr)

    def test_an_answer_that_is_not_a_size_stops_the_start(self):
        result, _ = self.run_step("df: unknown option")

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("could not measure", result.stderr)


if __name__ == "__main__":
    unittest.main()
