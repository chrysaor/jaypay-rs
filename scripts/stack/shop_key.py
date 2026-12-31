#!/usr/bin/env python3
import json
import os
import sys

import seed

SETTING = "SHOP_JAYPAY_API_KEY"
SCOPES = ["CHECKOUT"]
SHOP = {"name": "Third Shelf Coffee Goods", "email": "third-shelf@example.com", "address": "Seoul", "corp": True,
        "bankAccountNumber": "SEED-0000-0100", "representativeName": "Example Representative"}
BANK = "Shinhan Bank"
PREFIX_LENGTH = 11


def fail(message):
    sys.exit(f"shop-key: FAILED: {message}")


class Stack:
    def __init__(self, site, password, admin, operator):
        self.seed = seed.Seed(site, password, admin, operator)

    def merchant(self):
        member = seed.join(self.seed, SHOP)
        seed.open_shop(self.seed, member, BANK, SHOP)
        return member

    def keys_path(self, member):
        return f"/api/payment/merchants/{member.membership_id}/api-keys"

    def answer(self, what, reply):
        status, text = reply
        if status != 200:
            fail(f"{what} answered HTTP {status}: {seed.field(text, 'error')}")
        return json.loads(text)

    def issue(self, member, scopes):
        return self.answer("creating an API key", self.seed.call("POST", self.keys_path(member), {"scopes": scopes}, member.bearer()))

    def listed(self, member):
        first = f"{self.keys_path(member)}?size=200"
        keys, asked = [], first
        while True:
            page = self.answer("the API keys of the shop", self.seed.call("GET", asked, None, member.bearer()))
            keys.extend(page["keys"])
            if page["nextBefore"] is None:
                return keys
            asked = f"{first}&before={page['nextBefore']}"

    def revoke(self, member, key_id):
        self.answer(f"revoking the API key {key_id}", self.seed.call("DELETE", f"{self.keys_path(member)}/{key_id}", None, member.bearer()))


def read_lines(path):
    if not os.path.exists(path):
        return []
    with open(path, encoding="utf-8") as handle:
        return handle.read().splitlines()


def held(path):
    for line in read_lines(path):
        if line.startswith(f"{SETTING}="):
            return line.split("=", 1)[1]
    return ""


def write(path, value):
    lines = read_lines(path)
    entry = f"{SETTING}={value}"
    if any(line.startswith(f"{SETTING}=") for line in lines):
        lines = [entry if line.startswith(f"{SETTING}=") else line for line in lines]
    else:
        lines.append(entry)
    descriptor = os.open(path + ".tmp", os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
        handle.write("\n".join(lines) + "\n")
    os.replace(path + ".tmp", path)
    os.chmod(path, 0o600)


def issue(stack, member, path):
    created = stack.issue(member, SCOPES)
    value = created.get("key") or ""
    if not value:
        fail("creating an API key answered without a key")
    write(path, value)
    print(f"shop-key: the shop holds the new key {created['prefix']}, id {created['keyId']}, in {SETTING}. Its earlier keys stay valid until make shop-key retires them")


def retire(stack, member, path):
    prefix = held(path)[:PREFIX_LENGTH]
    keys = [key for key in stack.listed(member) if not key.get("revokedAt")]
    if not any(key["prefix"] == prefix for key in keys):
        fail(f"{SETTING} holds no valid key of the shop, so it revoked nothing. Run make shop-key again")
    for key in keys:
        if key["prefix"] != prefix:
            stack.revoke(member, key["keyId"])
            print(f"shop-key: revoked the earlier key {key['prefix']}, id {key['keyId']}")


def main():
    if len(sys.argv) != 2 or sys.argv[1] not in ("issue", "retire"):
        sys.exit("usage: shop_key.py issue|retire")
    stack = Stack(os.environ.get("SEED_WEB_URL", "http://localhost:8090"), seed.password_from(seed.ENV_FILE),
                  os.environ.get("SEED_ADMIN_URL", "http://localhost:8091"), seed.operator_from(seed.ENV_FILE))
    member = stack.merchant()
    {"issue": issue, "retire": retire}[sys.argv[1]](stack, member, seed.ENV_FILE)


if __name__ == "__main__":
    main()
