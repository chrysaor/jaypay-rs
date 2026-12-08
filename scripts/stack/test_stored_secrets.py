import json
import os
import secrets
import tempfile
import unittest

import stored_secrets


def row(service, **columns):
    return json.dumps({"ServiceName": service, **columns})


class StoredSecretsTest(unittest.TestCase):
    def setUp(self):
        self.value = secrets.token_hex(24)
        self.values = {"POSTGRES_PASSWORD": self.value}

    def env(self, lines):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = os.path.join(folder.name, ".env")
        with open(path, "w", encoding="utf-8") as handle:
            handle.write("\n".join(lines) + "\n")
        return path

    def test_a_row_without_a_value_is_not_a_finding(self):
        rows = [row("postgres", Body="database system is ready to accept connections")]

        self.assertEqual(stored_secrets.findings(self.values, rows), {})

    def test_a_value_in_the_body_is_counted_for_its_key_and_its_service(self):
        rows = [row("postgres", Body=f"the role was altered with {self.value}"), row("postgres", Body="ready"),
                row("keycloak", Body=f"connecting with {self.value}")]

        self.assertEqual(stored_secrets.findings(self.values, rows), {("POSTGRES_PASSWORD", "keycloak"): 1, ("POSTGRES_PASSWORD", "postgres"): 1})

    def test_a_value_in_an_attribute_is_found(self):
        rows = [row("money-service", Body="request", LogAttributes={"db.statement": f"ALTER ROLE jaypay WITH {self.value}"})]

        self.assertEqual(stored_secrets.findings(self.values, rows), {("POSTGRES_PASSWORD", "money-service"): 1})

    def test_a_value_with_characters_that_json_escapes_is_found(self):
        value = secrets.token_hex(8) + '"\\' + secrets.token_hex(8)
        rows = [row("vault", Body=f"started with {value}")]

        self.assertEqual(stored_secrets.findings({"VAULT_TOKEN": value}, rows), {("VAULT_TOKEN", "vault"): 1})

    def test_the_values_of_the_env_file_leave_out_the_user_names_and_the_comments(self):
        path = self.env([f"POSTGRES_PASSWORD={self.value}", "STAFF_ADMIN_USERNAME=admin-" + secrets.token_hex(3), "# a comment", ""])

        self.assertEqual(stored_secrets.secret_values(path), self.values)

    def test_a_value_too_short_to_tell_from_ordinary_text_stops_the_check(self):
        path = self.env(["VAULT_TOKEN=" + secrets.token_hex(2)])

        with self.assertRaises(SystemExit) as stopped:
            stored_secrets.secret_values(path)

        self.assertIn("VAULT_TOKEN", str(stopped.exception))

    def test_the_report_names_the_key_and_never_prints_the_value(self):
        found = stored_secrets.findings(self.values, [row("postgres", Body=self.value)])

        lines = stored_secrets.report("otel_logs", found)

        self.assertEqual(lines, ["otel_logs: POSTGRES_PASSWORD in 1 row(s) of postgres"])
        self.assertNotIn(self.value, "\n".join(lines))


if __name__ == "__main__":
    unittest.main()
