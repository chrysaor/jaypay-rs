import unittest

import backend_scope

PARTS = {
    "payment": {"VERIFY_BACKEND_PACKAGES": "payment-service", "VERIFY_BACKEND_SHARE": "1/2"},
    "transfers": {"VERIFY_BACKEND_PACKAGES": "remittance-service banking-service"},
    "rest": {"VERIFY_BACKEND_EXCLUDE": "payment-service remittance-service banking-service"},
}


def scope(part, affected):
    return backend_scope.scope({**PARTS[part], "VERIFY_BACKEND_AFFECTED": affected})


class BackendScopeTest(unittest.TestCase):
    def test_a_part_keeps_its_own_crates_among_the_affected_ones(self):
        self.assertEqual(scope("transfers", "banking-service jaypay-common payment-service"), (["-p", "banking-service"], []))
        self.assertEqual(scope("payment", "banking-service jaypay-common payment-service"), (["-p", "payment-service"], []))

    def test_the_last_part_lints_every_affected_crate_and_tests_what_no_other_part_does(self):
        self.assertEqual(
            scope("rest", "banking-service jaypay-common"),
            (["-p", "jaypay-common"], ["-p", "banking-service", "-p", "jaypay-common"]),
        )

    def test_the_last_part_lints_a_crate_that_only_another_part_tests(self):
        self.assertEqual(scope("rest", "banking-service"), ([], ["-p", "banking-service"]))

    def test_a_part_without_an_affected_crate_has_nothing_to_do(self):
        self.assertEqual(scope("payment", "wallet-service"), ([], []))

    def test_no_affected_crate_leaves_every_part_without_work(self):
        for part in PARTS:
            self.assertEqual(scope(part, "none"), ([], []))

    def test_all_runs_each_part_whole(self):
        self.assertEqual(scope("transfers", "all"), (["-p", "remittance-service", "-p", "banking-service"], []))
        self.assertEqual(
            scope("rest", "all"),
            (
                ["--workspace", "--exclude", "payment-service", "--exclude", "remittance-service", "--exclude", "banking-service"],
                ["--workspace"],
            ),
        )

    def test_an_answer_that_was_lost_is_refused_and_not_read_as_no_crate(self):
        with self.assertRaises(backend_scope.Refused):
            scope("rest", "")
        with self.assertRaises(backend_scope.Refused):
            backend_scope.scope(PARTS["rest"])


if __name__ == "__main__":
    unittest.main()
