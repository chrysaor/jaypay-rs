import io
import json
import os
import secrets
import stat
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock

import shop_key


def generated():
    return f"jp_{secrets.token_hex(32)}"


class Stack:
    def __init__(self):
        self.keys = []
        self.calls = []

    def issue(self, member, scopes):
        value = generated()
        entry = {"keyId": len(self.keys) + 1, "prefix": value[:11], "scopes": scopes, "revokedAt": None}
        self.keys.append(entry)
        self.calls.append(("issue", tuple(scopes)))
        return {**entry, "key": value}

    def listed(self, member):
        return [dict(key) for key in self.keys]

    def revoke(self, member, key_id):
        self.calls.append(("revoke", key_id))
        next(key for key in self.keys if key["keyId"] == key_id)["revokedAt"] = "2026-12-07T00:00:00Z"


class Member:
    membership_id = "7"

    def bearer(self):
        return ""


class PagedSite:
    def __init__(self, pages):
        self.pages = pages
        self.asked = []

    def call(self, method, path, body, bearer):
        self.asked.append((method, path))
        return 200, json.dumps(self.pages[path])


class ShopKeyTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = os.path.join(self.directory.name, ".env")
        with open(self.path, "w", encoding="utf-8") as handle:
            handle.write("FIRST=one\nSHOP_JAYPAY_API_KEY=\nLAST=three\n")

    def settings(self):
        with open(self.path, encoding="utf-8") as handle:
            return dict(line.split("=", 1) for line in handle.read().splitlines())

    def test_the_shop_registers_its_bank_account_before_it_gets_a_key(self):
        stack = object.__new__(shop_key.Stack)
        stack.seed = object()
        member = Member()
        with mock.patch.object(shop_key.seed, "join", return_value=member), \
                mock.patch.object(shop_key.seed, "link_bank_account") as linked:
            self.assertIs(stack.merchant(), member)

        linked.assert_called_once_with(stack.seed, member, shop_key.BANK, shop_key.SHOP["bankAccountNumber"])

    def test_issue_writes_the_key_in_place_and_keeps_the_file_private(self):
        stack = Stack()
        output = io.StringIO()

        with redirect_stdout(output):
            shop_key.issue(stack, "7", self.path)

        written = self.settings()
        self.assertEqual(list(written), ["FIRST", "SHOP_JAYPAY_API_KEY", "LAST"])
        self.assertRegex(written["SHOP_JAYPAY_API_KEY"], r"^jp_[0-9a-f]{64}$")
        self.assertEqual((written["FIRST"], written["LAST"]), ("one", "three"))
        self.assertEqual(stat.S_IMODE(os.stat(self.path).st_mode), 0o600)
        self.assertEqual(stack.calls, [("issue", ("CHECKOUT",))])

    def test_issue_prints_the_prefix_and_never_the_key(self):
        stack = Stack()
        output = io.StringIO()

        with redirect_stdout(output):
            shop_key.issue(stack, "7", self.path)

        value = self.settings()["SHOP_JAYPAY_API_KEY"]
        self.assertNotIn(value, output.getvalue())
        self.assertIn(value[:11], output.getvalue())

    def test_issue_adds_the_setting_to_a_file_that_lacks_it(self):
        with open(self.path, "w", encoding="utf-8") as handle:
            handle.write("FIRST=one\n")

        with redirect_stdout(io.StringIO()):
            shop_key.issue(Stack(), "7", self.path)

        self.assertEqual(list(self.settings()), ["FIRST", "SHOP_JAYPAY_API_KEY"])

    def test_a_second_issue_leaves_the_first_key_valid_until_retire(self):
        stack = Stack()
        with redirect_stdout(io.StringIO()):
            shop_key.issue(stack, "7", self.path)
            first = self.settings()["SHOP_JAYPAY_API_KEY"]
            shop_key.issue(stack, "7", self.path)

            self.assertEqual([key["revokedAt"] for key in stack.keys], [None, None])
            self.assertNotEqual(self.settings()["SHOP_JAYPAY_API_KEY"], first)

            shop_key.retire(stack, "7", self.path)

        self.assertEqual([key["revokedAt"] is None for key in stack.keys], [False, True])
        self.assertEqual(stack.calls[-1], ("revoke", 1))

    def test_retire_revokes_nothing_when_the_file_holds_no_key_of_the_merchant(self):
        stack = Stack()
        with redirect_stdout(io.StringIO()):
            shop_key.issue(stack, "7", self.path)
        with open(self.path, "w", encoding="utf-8") as handle:
            handle.write(f"SHOP_JAYPAY_API_KEY={generated()}\n")

        with self.assertRaises(SystemExit) as stopped:
            shop_key.retire(stack, "7", self.path)

        self.assertIn("revoked nothing", str(stopped.exception))
        self.assertEqual(stack.keys[0]["revokedAt"], None)

    def test_the_keys_of_the_shop_are_read_to_the_last_page(self):
        path = "/api/payment/merchants/7/api-keys?size=200"
        site = PagedSite({
            path: {"keys": [{"keyId": 3}, {"keyId": 2}], "nextBefore": 2},
            f"{path}&before=2": {"keys": [{"keyId": 1}], "nextBefore": None},
        })
        with mock.patch.object(shop_key.seed, "Seed", return_value=site):
            stack = shop_key.Stack("", "", "", "")

        self.assertEqual([key["keyId"] for key in stack.listed(Member())], [3, 2, 1])
        self.assertEqual(site.asked, [("GET", path), ("GET", f"{path}&before=2")])


if __name__ == "__main__":
    unittest.main()
