import contextlib
import importlib.util
import io
import os
import secrets
import tempfile
import unittest

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("init_env", os.path.join(SCRIPTS, "init-env.py"))
init_env = importlib.util.module_from_spec(spec)
spec.loader.exec_module(init_env)

VOLUMES = ["jaypay_postgres-18-data", "jaypay_kafka-data"]


def no_volumes():
    return []


def project_volumes():
    return list(VOLUMES)


class InitEnvTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.target = os.path.join(folder.name, ".env")

    def init(self, volumes):
        with contextlib.redirect_stdout(io.StringIO()):
            init_env.init(self.target, volumes)

    def test_a_missing_env_with_no_volumes_of_the_project_is_written(self):
        self.init(no_volumes)

        self.assertIn("POSTGRES_PASSWORD", dict(init_env.read_env(self.target)))

    def test_a_missing_env_with_volumes_of_the_project_stops_without_writing_one(self):
        with self.assertRaises(SystemExit) as stopped:
            self.init(project_volumes)

        message = str(stopped.exception.code)
        self.assertFalse(os.path.exists(self.target))
        for volume in VOLUMES:
            self.assertIn(volume, message)
        self.assertIn("password authentication failed", message)
        self.assertIn("Copy infra/docker/.env from the checkout that created", message)

    def test_an_existing_env_is_kept_although_volumes_of_the_project_exist(self):
        value = secrets.token_hex(16)
        with open(self.target, "w", encoding="utf-8") as handle:
            handle.write(f"POSTGRES_PASSWORD={value}\n")

        self.init(project_volumes)

        self.assertEqual(dict(init_env.read_env(self.target))["POSTGRES_PASSWORD"], value)


if __name__ == "__main__":
    unittest.main()
