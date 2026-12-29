import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]

DOCKER = r"""
echo "$*" >> "$SMOKE_DIR/calls"
case "$*" in
  run*) [ "$CASE" != unknown ] && echo 'bash-5.3.0-r0' || exit 1 ;;
  *--target\ deps*)
    case "$CASE:$*" in
      broken:*--cache-from*) echo "ERROR: failed to import cache manifest"; exit 1 ;;
      compile:*) echo "#8 [deps 2/2] RUN cargo auditable build"; exit 1 ;;
    esac
    echo "#8 [deps 2/2] RUN cargo auditable build"
    case "$CASE:$*" in
      miss:*) echo "#8 DONE 45s" ;;
      *--cache-from*|*--cache-to*) echo "#8 CACHED" ;;
      *) echo "#8 DONE 43s" ;;
    esac ;;
  *--load*)
    echo "#8 [deps 2/2] RUN cargo auditable build"
    if [ "$CASE" = evicted ]; then echo "#8 DONE 40s"; else echo "#8 CACHED"; fi
    echo "#9 [build 2/2] RUN find libs services"
    case "$CASE" in
      cached) echo "#9 CACHED" ;;
      failed) exit 1 ;;
      *) echo "#9 0.3 Compiling payment-service" ;;
    esac ;;
esac
"""


class SmokeBuild(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.output = self.root / "outputs"
        self.calls = self.root / "calls"
        for name, code in {"docker": DOCKER, "make": 'echo "$*" >> "$SMOKE_DIR/calls"', "uname": "echo x86_64"}.items():
            tool = self.root / name
            tool.write_text("#!/bin/bash\n" + code)
            tool.chmod(0o755)

    def invoke(self, stage, case="", success=True):
        result = subprocess.run(["bash", "scripts/verify/smoke_build.sh", stage], cwd=ROOT,
                                env={"PATH": f"{self.root}:{os.environ['PATH']}", "SMOKE_DIR": str(self.root),
                                     "GITHUB_RUN_ID": "123", "GITHUB_OUTPUT": str(self.output), "CASE": case},
                                capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        return self.calls.read_text()

    def test_only_generated_sources_go_to_the_dependency_target(self):
        self.invoke("prepare")
        self.assertEqual((self.root / "packages").read_text(), "bash-5.3.0-r0\n")
        stubs = self.root / "stubs"
        self.assertTrue(all(p.read_text() in ("", "fn main() {}\n") for p in stubs.rglob("*.rs")))
        recipe = (self.root / "Dockerfile").read_text()
        self.assertLess(recipe.index("/smoke-packages"), recipe.index("FROM toolchain AS deps"))
        self.assertNotIn("COPY . .", recipe.split("FROM deps AS build")[0])

    def test_unknown_package_inventory_is_unusable(self):
        self.invoke("prepare", "unknown", success=False)

    def test_hit_uses_import_only_for_dependency_probe(self):
        (self.root / "import").mkdir()
        calls = self.invoke("build")
        self.assertEqual(calls.count("--cache-from"), 1)
        self.assertIn("--target deps", calls)
        self.assertIn("--load", calls)
        self.assertIn("images SERVICES=", calls)
        self.assertNotIn("cold=true", self.output.read_text())

    def test_silent_miss_marks_cold(self):
        (self.root / "import").mkdir()
        calls = self.invoke("build", "miss")
        self.assertIn("cold=true", self.output.read_text())
        self.assertEqual(calls.count("buildx create"), 1)

    def test_probe_hit_alone_does_not_count_as_a_workspace_build_hit(self):
        (self.root / "import").mkdir()
        self.invoke("build", "evicted")
        self.assertIn("cold=true", self.output.read_text())

    def test_import_error_uses_fresh_builder_only_once(self):
        (self.root / "import").mkdir()
        calls = self.invoke("build", "broken")
        self.assertEqual(calls.count("buildx create"), 2)
        self.assertEqual(calls.count("--cache-from"), 1)
        self.assertIn("cold=true", self.output.read_text())

    def test_compile_errors_and_missing_real_compile_are_fatal(self):
        (self.root / "import").mkdir()
        for case in ("failed", "compile", "cached"):
            self.calls.write_text("")
            calls = self.invoke("build", case, success=False)
            self.assertEqual(calls.count("buildx create"), 1)
            self.assertNotIn("images SERVICES=", calls)

    def test_export_rejects_a_rebuilt_target(self):
        calls = self.invoke("export", "miss", success=False)
        self.assertIn("type=local,mode=min", calls)
        self.assertTrue(calls.strip().endswith("/stubs"))
