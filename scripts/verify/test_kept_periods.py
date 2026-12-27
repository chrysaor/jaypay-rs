import os
import tempfile
import unittest

import kept_periods

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")

LIB = "pub const KEEP_HANDLED_RECHARGES: Duration = Duration::from_secs(30 * 24 * 60 * 60);\n"
WALLET = "pub const KEEP_HANDLED_MESSAGES: Duration = Duration::from_secs(14 * 24 * 60 * 60);\n"


class KeptPeriodsTest(unittest.TestCase):
    def repository(self, hours="168", lib=LIB, wallet=WALLET, quoted=True, without=None):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for path in kept_periods.BROKERS:
            value = f'"{hours}"' if quoted and "compose" not in path else hours
            line = "" if path == without else f"  {kept_periods.RETENTION}: {value}\n"
            self.write(folder.name, path, "env:\n  KAFKA_NODE_ID: 1\n" + line)
        self.write(folder.name, kept_periods.INBOXES[0][0], lib)
        self.write(folder.name, kept_periods.INBOXES[1][0], wallet)
        return folder.name

    def write(self, root, path, text):
        os.makedirs(os.path.dirname(os.path.join(root, path)), exist_ok=True)
        with open(os.path.join(root, path), "w", encoding="utf-8") as handle:
            handle.write(text)

    def test_the_repository_keeps_a_handled_message_longer_than_a_broker_keeps_a_record(self):
        self.assertEqual(kept_periods.problems(ROOT), [])

    def test_a_week_on_the_topic_and_thirty_days_in_the_inbox_pass(self):
        self.assertEqual(kept_periods.problems(self.repository()), [])

    def test_a_broker_without_a_retention_fails(self):
        without = kept_periods.BROKERS[2]
        found = kept_periods.problems(self.repository(without=without))
        self.assertEqual(len(found), 1)
        self.assertIn(without, found[0])

    def test_a_topic_kept_as_long_as_the_inbox_fails(self):
        found = kept_periods.problems(self.repository(hours="720"))
        self.assertEqual(len(found), 2)
        self.assertIn("KEEP_HANDLED_RECHARGES", found[0])
        self.assertIn("KEEP_HANDLED_MESSAGES", found[1])

    def test_a_topic_kept_as_long_as_the_inbox_of_wallet_service_fails(self):
        found = kept_periods.problems(self.repository(hours="336"))
        self.assertEqual(len(found), 1)
        self.assertIn("KEEP_HANDLED_MESSAGES", found[0])

    def test_one_broker_that_keeps_longer_than_the_inbox_fails(self):
        root = self.repository()
        self.write(root, kept_periods.BROKERS[3], f'env:\n  {kept_periods.RETENTION}: "1000"\n')
        self.assertEqual(len(kept_periods.problems(root)), 2)

    def test_an_inbox_kept_shorter_fails(self):
        lib = "pub const KEEP_HANDLED_RECHARGES: Duration = Duration::from_secs(24 * 60 * 60);\n"
        self.assertEqual(len(kept_periods.problems(self.repository(lib=lib))), 1)

    def test_a_constant_that_is_gone_fails(self):
        found = kept_periods.problems(self.repository(lib="pub const OTHER: u32 = 1;\n"))
        self.assertEqual(len(found), 1)
        self.assertIn("no constant", found[0])


if __name__ == "__main__":
    unittest.main()
