import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
DOCKER = """#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
if args == ["image", "inspect", "--help"]:
    if not os.environ.get("CLASSIC"):
        print("--platform")
    sys.exit(0)
with open(os.environ["CALLS"], "a") as handle:
    print(json.dumps(args), file=handle)
if args[:2] == ["image", "inspect"]:
    if not os.environ.get("CLASSIC"):
        assert args[2:4] == ["--platform", "linux/" + os.environ["ARCH"]]
    for name in args[4 if os.environ.get("CLASSIC") else 6:]:
        if name == os.environ.get("MISSING"):
            sys.exit(1)
        digit = os.environ.get("DIGIT", "a") if name == "jaypay/web:latest" else "b"
        print(os.environ.get("PLATFORM", "linux/amd64"), "sha256:" + digit * 64)
elif args[0] not in ("save", "load"):
    sys.exit(2)
"""


class ImageHandoff(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name)
        docker = self.work / "docker"
        docker.write_text(DOCKER)
        docker.chmod(0o755)
        self.calls = self.work / "calls"
        self.archive = self.work / "bundle.tar"
        self.report = self.work / "scan.json"

    def make(self, target, success=True, **overrides):
        env = dict(os.environ, PATH=f"{self.work}:{os.environ['PATH']}", ARCH="amd64", CALLS=str(self.calls),
                   ARCHIVE=str(self.archive), SCAN_RESULT=str(self.report), AMD64_SCAN="", ARM64_SCAN="")
        env.update(overrides)
        result = subprocess.run(["make", "-s", "--no-print-directory", target, "IMAGES=web gateway grafana"],
                                cwd=ROOT, env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        return result.stdout.strip()

    def test_only_the_publishable_names_are_saved_and_checked_again_after_load(self):
        fingerprint = self.make("image-fingerprint")
        self.assertRegex(fingerprint, r"^[a-f0-9]{64}$")
        self.make("save-images", FINGERPRINT=fingerprint)
        self.make("load-images", FINGERPRINT=fingerprint)
        calls = [json.loads(line) for line in self.calls.read_text().splitlines()]
        self.assertEqual([c[0] for c in calls], ["image", "image", "save", "load", "image"])
        self.assertEqual(calls[2], ["save", "--platform", "linux/amd64", "--output", str(self.archive), "jaypay/web:latest", "jaypay/grafana:latest"])
        self.assertEqual(calls[3], ["load", "--platform", "linux/amd64", "--input", str(self.archive)])

    def test_release_push_selects_only_the_scanned_platform(self):
        result = subprocess.run(["make", "-n", "push", "IMAGES=web", "ARCH=arm64", "TAG=probe-arm64"],
                                cwd=ROOT, check=True, capture_output=True, text=True)
        self.assertIn("docker push --platform linux/arm64 ", result.stdout)

    def test_older_inspect_still_checks_the_platform(self):
        self.assertEqual(self.make("image-fingerprint"), self.make("image-fingerprint", CLASSIC="1"))
        self.make("image-fingerprint", False, CLASSIC="1", PLATFORM="linux/arm64")

    def test_changed_image_stops_save_and_refuses_load(self):
        fingerprint = self.make("image-fingerprint")
        self.make("save-images", False, FINGERPRINT=fingerprint, DIGIT="d")
        self.assertNotIn('"save"', self.calls.read_text())
        self.make("load-images", False, FINGERPRINT=fingerprint, DIGIT="d")
        self.make("load-images", False, FINGERPRINT=fingerprint, MISSING="jaypay/web:latest")
        self.make("load-images", False, FINGERPRINT=fingerprint, PLATFORM="linux/arm64")

    def test_missing_fingerprint_stops_before_loading_an_archive(self):
        self.make("load-images", False, FINGERPRINT="")
        self.assertFalse(self.calls.exists())

    def test_unknown_platform_and_malformed_id_fail_closed(self):
        self.make("image-fingerprint", False, ARCH="arm64")
        self.make("image-fingerprint", False, DIGIT="z")
        arm = self.make("image-fingerprint", ARCH="arm64", PLATFORM="linux/arm64")
        self.assertNotEqual(arm, self.make("image-fingerprint"))

    def test_scan_notices_only_relay_known_images_and_counts(self):
        item = dict(image="jaypay/gateway", error=False, blocked=1, unused=2)
        bad = [dict(item, image="other"), dict(item, error="false"), dict(item, blocked=True),
               dict(item, unused=-1), dict(item, blocked="untrusted")]
        self.make("scan-notice", AMD64_SCAN=json.dumps([*bad, dict(item, detail="$(error must not evaluate the report)")]),
                  ARM64_SCAN=json.dumps([item]))
        self.assertEqual(json.loads(self.report.read_text()),
                         [dict(item, image=f"jaypay/gateway [{arch}]") for arch in ("amd64", "arm64")])

    def test_missing_report_is_visible_alongside_a_blocking_result(self):
        item = dict(image="jaypay/web", error=False, blocked=1, unused=0)
        self.make("scan-notice", AMD64_SCAN="null", ARM64_SCAN=json.dumps([item]))
        records = json.loads(self.report.read_text())
        self.assertEqual(records[0], dict(item, image="jaypay/web [arm64]"))
        self.assertEqual(records[1], dict(image="amd64", error=True, blocked=0, unused=0))

    def test_unavailable_scan_keeps_the_generic_failure_notice(self):
        self.report.write_text("previous attempt")
        self.make("scan-notice", AMD64_SCAN="null", ARM64_SCAN="broken")
        self.assertFalse(self.report.exists())
