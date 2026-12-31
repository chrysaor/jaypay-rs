import pathlib
import subprocess
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("keep-schemas.sh")


class KeepSchemas(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.used = pathlib.Path(folder.name, "used")
        self.kept = pathlib.Path(folder.name, "kept")
        self.used.mkdir()
        self.kept.mkdir()

    def keep(self):
        return subprocess.run([SCRIPT, self.used, self.kept], capture_output=True, text=True)

    def test_a_schema_that_is_kept_is_not_replaced_while_another_run_may_copy_it(self):
        (self.kept / "deployment").write_text("kept")
        (self.used / "deployment").write_text("kept")
        before = (self.kept / "deployment").stat().st_ino

        done = self.keep()

        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual((self.kept / "deployment").stat().st_ino, before)

    def test_a_schema_that_is_new_is_kept_beside_the_others(self):
        (self.kept / "deployment").write_text("kept")
        (self.used / "service").write_text("new")

        done = self.keep()

        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual({schema.name: schema.read_text() for schema in self.kept.iterdir()},
                         {"deployment": "kept", "service": "new"})

    def test_the_next_attempt_of_a_run_can_copy_what_the_last_one_kept(self):
        (self.kept / "deployment").write_text("kept")
        (self.used / "deployment").write_text("kept")
        (self.used / "service").write_text("new")
        self.keep()

        copied = subprocess.run(["cp", "-R", f"{self.kept}/.", f"{self.used}/"], capture_output=True, text=True)

        self.assertEqual((copied.returncode, copied.stderr), (0, ""))
        self.assertEqual({schema.name for schema in self.used.iterdir()}, {"deployment", "service"})

    def test_a_run_that_used_no_schema_keeps_nothing(self):
        done = self.keep()

        self.assertEqual((done.returncode, done.stderr), (0, ""))
        self.assertEqual(list(self.kept.iterdir()), [])

    def test_a_schema_that_can_not_be_kept_fails(self):
        (self.used / "service").write_text("new")
        self.kept.rmdir()

        self.assertNotEqual(self.keep().returncode, 0)


if __name__ == "__main__":
    unittest.main()
