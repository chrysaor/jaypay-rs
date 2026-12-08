import os
import pathlib
import stat
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]

KUBECTL = """#!/usr/bin/env bash
state=$FAKE_STATE
echo "$*" >>"$state/calls"
case "$*" in
  *"get secret envoy-gateway"*) [ -e "$state/secret" ] ;;
  *"get job"*jsonpath*) [ -e "$state/failed" ] && printf True; true ;;
  *"get job"*"--output name"*) [ -e "$state/job" ] && echo job.batch/eg-gateway-helm-certgen; true ;;
  *"logs job/"*) echo "dial tcp 10.96.0.1:443: i/o timeout" ;;
  *"delete job"*) rm -f "$state/failed" "$state/job" ;;
  *"apply"*) touch "$state/job" "$state/secret" ;;
esac
"""


class GatewayCertificates(unittest.TestCase):
    def run_step(self, *present):
        with tempfile.TemporaryDirectory() as work:
            state = pathlib.Path(work)
            for name in present:
                (state / name).touch()
            kubectl = state / "kubectl"
            kubectl.write_text(KUBECTL)
            kubectl.chmod(kubectl.stat().st_mode | stat.S_IEXEC)
            env = dict(os.environ, PATH=f"{work}:{os.environ['PATH']}", FAKE_STATE=work, K8S_POLL="0")
            result = subprocess.run([str(ROOT / "scripts" / "cluster" / "k8s.sh"), "gateway-certificates"],
                                    capture_output=True, text=True, env=env, timeout=60)
            calls = (state / "calls").read_text()
            return result, calls

    def test_a_secret_that_exists_needs_nothing(self):
        result, calls = self.run_step("job", "secret")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("apply", calls)

    def test_a_failed_job_is_deleted_and_created_again_and_its_log_is_shown(self):
        result, calls = self.run_step("job", "failed")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("delete job eg-gateway-helm-certgen", calls)
        self.assertIn("apply", calls)
        self.assertIn("dial tcp 10.96.0.1:443: i/o timeout", result.stdout)

    def test_a_job_that_is_gone_without_a_secret_is_created_again(self):
        result, calls = self.run_step()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("apply", calls)
        self.assertNotIn("delete job", calls)


if __name__ == "__main__":
    unittest.main()
