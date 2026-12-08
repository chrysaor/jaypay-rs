import json
import os
import secrets
import subprocess
import sys
import tempfile
import unittest

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "secret_document.py")


class SecretDocumentTest(unittest.TestCase):
    def document(self, lines, *arguments):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = os.path.join(folder.name, "secrets.env")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")
        return subprocess.run([sys.executable, SCRIPT, path, *arguments], capture_output=True, text=True)

    def test_every_key_with_a_value_is_in_the_document(self):
        first, second = secrets.token_hex(12), secrets.token_hex(12)

        result = self.document([f"FIRST={first}", "", "# a note", f"SECOND={second}", "EMPTY="])

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {"FIRST": first, "SECOND": second})

    def test_a_value_keeps_its_equals_signs(self):
        value = secrets.token_hex(8) + "==" + secrets.token_hex(4)

        result = self.document([f"ENCODED={value}"])

        self.assertEqual(json.loads(result.stdout), {"ENCODED": value})

    def test_a_key_that_comes_from_elsewhere_is_left_out(self):
        kept = secrets.token_hex(12)

        result = self.document([f"KEPT={kept}", f"ELSEWHERE={secrets.token_hex(12)}"], "--without", "ELSEWHERE")

        self.assertEqual(json.loads(result.stdout), {"KEPT": kept})

    def test_a_file_that_is_missing_fails_and_prints_no_document(self):
        result = subprocess.run([sys.executable, SCRIPT, "/nonexistent/secrets.env"], capture_output=True, text=True)

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")
        self.assertIn("secret-document: FAILED", result.stderr)

    def test_a_file_without_a_value_fails(self):
        result = self.document(["EMPTY=", "# nothing"])

        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
