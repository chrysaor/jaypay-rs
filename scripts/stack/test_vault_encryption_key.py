import os
import secrets
import stat
import subprocess
import tempfile
import unittest

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
SCRIPT = os.path.join(ROOT, "infra", "docker", "vault", "encryption-key.sh")

FAKE_VAULT = """#!/bin/sh
echo "$*" >>"$CALLS"
case "$1 $2" in
  "token lookup")
    held=$(cat "$HELD")
    [ "$held" -gt 0 ]
    exit $?
    ;;
  "token create")
    made=$(($(cat "$MADE") + 1))
    echo "$made" >"$MADE"
    if [ "$made" -gt "$LOST" ]; then echo 1 >"$HELD"; fi
    exit 0
    ;;
  "secrets list")
    echo "kv-v1/data/encrypt/ kv"
    exit 0
    ;;
esac
exit 0
"""

FAKE_SLEEP = """#!/bin/sh
exit 0
"""


def written(lost):
    with tempfile.TemporaryDirectory() as work:
        for name, text in (("vault", FAKE_VAULT), ("sleep", FAKE_SLEEP)):
            path = os.path.join(work, name)
            with open(path, "w") as file:
                file.write(text)
            os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
        for name, text in (("held", "0"), ("made", "0"), ("calls", "")):
            with open(os.path.join(work, name), "w") as file:
                file.write(text)
        env = {
            "PATH": work + os.pathsep + os.environ["PATH"],
            "CALLS": os.path.join(work, "calls"),
            "HELD": os.path.join(work, "held"),
            "MADE": os.path.join(work, "made"),
            "LOST": str(lost),
            "ENCRYPTION_KEY": secrets.token_hex(16),
            "VAULT_MEMBERSHIP_TOKEN": secrets.token_hex(16),
        }
        done = subprocess.run(["sh", SCRIPT, "write"], env=env, capture_output=True, text=True, timeout=60)
        with open(os.path.join(work, "made")) as file:
            made = int(file.read())
        with open(os.path.join(work, "held")) as file:
            held = int(file.read())
        return done.returncode, made, held


class WriteTest(unittest.TestCase):
    def test_a_token_that_vault_keeps_is_created_once(self):
        self.assertEqual(written(0), (0, 1, 1))

    def test_a_token_that_vault_revokes_as_it_is_created_is_created_again(self):
        self.assertEqual(written(2), (0, 3, 1))

    def test_a_token_that_vault_never_keeps_fails_the_write(self):
        code, made, held = written(1000)
        self.assertNotEqual(code, 0)
        self.assertEqual(held, 0)
        self.assertGreater(made, 1)


if __name__ == "__main__":
    unittest.main()
