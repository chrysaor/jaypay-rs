#!/usr/bin/env python3
import base64
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request

import business_number
from sign_in import sign_in

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DATA = os.path.join(ROOT, "scripts", "stack", "seed.json")
ENV_FILE = os.path.join(ROOT, "infra", "docker", ".env")
PASSWORD_KEY = "SEED_CUSTOMER_PASSWORD"
REALM = "customer"
CLIENT = "jaypay-customer-site"
OPERATOR_USERNAME_KEY = "STAFF_OPERATOR_USERNAME"
OPERATOR_PASSWORD_KEY = "STAFF_OPERATOR_PASSWORD"
STAFF_REALM = "staff"
STAFF_CLIENT = "jaypay-admin-console"
EMAIL = re.compile(r"[a-z0-9.+-]+@example\.com")
ACCOUNT_NUMBER = re.compile(r"SEED-\d{4}-\d{4}")
ENTRY_ID = re.compile(r"[a-z0-9-]{1,32}")
MAX_AMOUNT = 10_000_000
TOKEN_LIFETIME_SECONDS = 60
TOP_UP_WAIT_SECONDS = 90
TOP_UP_POLL_SECONDS = 0.5


def load(path):
    with open(path, encoding="utf-8") as handle:
        return json.load(handle)


def settings_from(path):
    values = {}
    if os.path.exists(path):
        with open(path, encoding="utf-8") as handle:
            for line in handle.read().splitlines():
                if "=" in line and not line.lstrip().startswith("#"):
                    key, value = line.split("=", 1)
                    values[key.strip()] = value
    return values


def setting(path, key):
    value = settings_from(path).get(key, "")
    if value == "" or value.startswith("<"):
        sys.exit(f"seed: FAILED: {key} is not set in {os.path.relpath(path, ROOT)}, run python3 scripts/stack/init-env.py")
    return value


def password_from(path):
    return setting(path, PASSWORD_KEY)


def operator_from(path):
    return setting(path, OPERATOR_USERNAME_KEY), setting(path, OPERATOR_PASSWORD_KEY)


def money_moves(data):
    for top_up in data["topUps"]:
        yield top_up["id"], None, top_up["member"], top_up["amount"]
    for remittance in data["remittances"]:
        yield remittance["id"], remittance["from"], remittance.get("to"), remittance["amount"]
    for payment in data["payments"]:
        yield payment["id"], payment["payer"], None, payment["price"]


def problems(data):
    found = []
    customers = {}
    for customer in data["customers"]:
        if customer["key"] in customers:
            found.append(f"customer {customer['key']} is listed twice")
        customers[customer["key"]] = customer
        if not EMAIL.fullmatch(customer["email"]):
            found.append(f"{customer['email']} is not an address at example.com")
        if not ACCOUNT_NUMBER.fullmatch(customer["bankAccountNumber"]):
            found.append(f"{customer['bankAccountNumber']} of {customer['key']} is not shaped like SEED-0000-0000, so it could be a real account")
        if customer["corp"] != bool(customer.get("representativeName", "").strip()):
            found.append(f"{customer['key']} is {'corporate and names no' if customer['corp'] else 'a person and names a'} representativeName, which only the admission of a merchant takes")
    emails = [customer["email"] for customer in data["customers"]]
    found += [f"{email} is listed twice" for email in sorted(set(emails)) if emails.count(email) > 1]

    for remittance in data["remittances"]:
        if ("to" in remittance) == ("toBankAccountNumber" in remittance):
            found.append(f"{remittance['id']} names neither or both of to and toBankAccountNumber")
        if remittance.get("to") == remittance["from"]:
            found.append(f"{remittance['id']} sends from {remittance['from']} to the same member")
        if "toBankAccountNumber" in remittance and not ACCOUNT_NUMBER.fullmatch(remittance["toBankAccountNumber"]):
            found.append(f"{remittance['toBankAccountNumber']} of {remittance['id']} is not shaped like SEED-0000-0000, so it could be a real account")
    for payment in data["payments"]:
        merchant = customers.get(payment["merchant"])
        if merchant is None:
            found.append(f"{payment['id']} names the unknown member {payment['merchant']}")
        elif not merchant["corp"]:
            found.append(f"{payment['id']} pays {payment['merchant']}, which is not corporate")

    balances = dict.fromkeys(customers, 0)
    seen = set()
    for entry_id, source, target, amount in money_moves(data):
        if not ENTRY_ID.fullmatch(entry_id):
            found.append(f"{entry_id} is not 1 to 32 lowercase letters, digits or '-'")
        if entry_id in seen:
            found.append(f"{entry_id} is used twice")
        seen.add(entry_id)
        unknown = [member for member in (source, target) if member is not None and member not in customers]
        if unknown:
            found += [f"{entry_id} names the unknown member {member}" for member in unknown]
            continue
        if not isinstance(amount, int) or not 0 < amount <= MAX_AMOUNT:
            found.append(f"{entry_id} moves {amount}, not a whole amount from 1 to {MAX_AMOUNT}")
            continue
        if source is not None:
            if balances[source] < amount:
                found.append(f"{entry_id} takes {amount} from {source}, whose wallet holds {balances[source]} at that point")
                continue
            balances[source] -= amount
        if target is not None:
            balances[target] += amount
    return found


def claims(token):
    payload = token.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))


def field(text, name):
    try:
        value = json.loads(text)
    except ValueError:
        return None
    return value.get(name) if isinstance(value, dict) else value


class Seed:
    def __init__(self, site, password, admin, operator):
        self.site = site.rstrip("/")
        self.password = password
        self.admin = admin.rstrip("/")
        self.operator, self.operator_password = operator
        self.staff_token = None
        self.staff_signed_at = None

    def fail(self, message):
        message = message.replace(self.password, f"<{PASSWORD_KEY}>").replace(self.operator_password, f"<{OPERATOR_PASSWORD_KEY}>")
        sys.exit(f"seed: FAILED: {message}")

    def staff_bearer(self):
        if self.staff_signed_at is None or time.monotonic() - self.staff_signed_at >= TOKEN_LIFETIME_SECONDS:
            tokens, refusal = sign_in(self.admin, STAFF_REALM, STAFF_CLIENT, self.operator, self.operator_password)
            if tokens is None:
                self.fail(f"the staff account {self.operator} refused {OPERATOR_PASSWORD_KEY} ({refusal}), "
                          f"so no member becomes corporate")
            self.staff_token = tokens["access_token"]
            self.staff_signed_at = time.monotonic()
        return self.staff_token

    def call(self, method, path, body, token=None, base=None):
        base = base or self.site
        request = urllib.request.Request(f"{base}{path}", method=method, data=None if body is None else json.dumps(body).encode())
        request.add_header("X-JayPay-Service", "seed")
        if body is not None:
            request.add_header("Content-Type", "application/json")
        if token:
            request.add_header("Authorization", f"Bearer {token}")
        try:
            with urllib.request.urlopen(request, timeout=90) as reply:
                return reply.status, reply.read().decode()
        except urllib.error.HTTPError as error:
            return error.code, error.read().decode(errors="replace")
        except urllib.error.URLError as error:
            self.fail(f"no answer from {base}: {error.reason}. Is the stack up?")

    def expect(self, what, reply, name, *values):
        status, text = reply
        if status != 200 or field(text, name) not in values:
            self.fail(f"{what} answered HTTP {status}: {text[:300]}")


class Member:
    def __init__(self, seed, customer):
        self.seed = seed
        self.email = customer["email"]
        self.token = None
        self.signed_at = None
        self.membership_id = None

    def bearer(self):
        if self.signed_at is None or time.monotonic() - self.signed_at >= TOKEN_LIFETIME_SECONDS:
            tokens, refusal = sign_in(self.seed.site, REALM, CLIENT, self.email, self.seed.password)
            if tokens is None:
                self.seed.fail(f"{self.email} exists and refused {PASSWORD_KEY} ({refusal}). "
                               f"Delete the account in the Keycloak realm {REALM} or give it that password, then run the seed again")
            self.token = tokens["access_token"]
            self.signed_at = time.monotonic()
            self.membership_id = str(claims(self.token)["membership_id"])
        return self.token

    def call(self, path, body):
        return self.seed.call("POST", path, body, self.bearer())

    def request_id(self, entry_id):
        self.bearer()
        return f"seed-{self.membership_id}-{entry_id}"


def join(seed, customer):
    member = Member(seed, customer)
    status, text = seed.call("POST", "/api/membership/memberships", {
        "name": customer["name"],
        "email": customer["email"],
        "password": seed.password,
        "address": customer["address"],
        "corp": False,
    })
    if status == 200:
        outcome = "signed up"
    elif status == 409 and field(text, "error") == "EMAIL_TAKEN":
        outcome = "is a member already"
    else:
        seed.fail(f"the sign-up of {customer['email']} answered HTTP {status}: {text[:300]}")
    member.bearer()
    print(f"seed: {customer['email']} {outcome}, member {member.membership_id}")
    return member


def open_shop(seed, member, bank_name, customer):
    link_bank_account(seed, member, bank_name, customer["bankAccountNumber"])
    make_corporate(seed, member)
    admit(seed, member, customer["representativeName"])


def admit(seed, member, representative):
    member.bearer()
    status, text = seed.call("PUT", f"/api/payment/merchants/{member.membership_id}/admission", {
        "businessNumber": business_number.of_member(member.membership_id),
        "representativeName": representative,
        "termsAccepted": True,
    }, member.bearer())
    if status != 200:
        seed.fail(f"the admission of {member.email} as a merchant answered HTTP {status}: {text[:300]}")
    print(f"seed: {member.email} was admitted as a merchant")


def make_corporate(seed, member):
    path = f"/api/membership/memberships/{member.membership_id}"
    status, text = seed.call("GET", path, None, seed.staff_bearer(), seed.admin)
    if status != 200:
        seed.fail(f"the staff lookup of {member.email} answered HTTP {status}: {text[:300]}")
    found = json.loads(text)
    if found.get("corp") is True:
        print(f"seed: {member.email} is corporate already")
        return
    found.update(corp=True, reasonCode="CUSTOMER_REQUEST", reason="The seed makes a shop of the demo corporate")
    seed.expect(f"making {member.email} corporate", seed.call("PUT", path, found, seed.staff_bearer(), seed.admin), "corp", True)
    print(f"seed: the staff account {seed.operator} made {member.email} corporate")


def link_bank_account(seed, member, bank_name, number):
    token = member.bearer()
    status, text = seed.call("GET", f"/api/banking/banking/account/{member.membership_id}", None, token)
    if status == 200:
        print(f"seed: {member.email} has the bank account {field(text, 'bankAccountNumber')} already")
        return
    if status != 404:
        seed.fail(f"the bank account of {member.email} answered HTTP {status}: {text[:300]}")
    reply = member.call("/api/banking/banking/account/register", {
        "membershipId": member.membership_id, "bankName": bank_name, "bankAccountNumber": number,
    })
    if reply[0] != 200 or not field(reply[1], "aggregateIdentifier"):
        seed.fail(f"the registration of {number} for {member.email} answered HTTP {reply[0]}: {reply[1][:300]}")
    print(f"seed: {member.email} linked the bank account {number}")


def wait_for_the_bank(seed, member, entry_id, request_id):
    deadline = time.monotonic() + TOP_UP_WAIT_SECONDS
    while True:
        status, text = seed.call("GET", f"/api/money/money/top-ups/{member.membership_id}?size=200", None, member.bearer())
        if status != 200:
            seed.fail(f"the top-ups of {member.email} answered HTTP {status}: {text[:300]}")
        found = [top_up["status"] for top_up in json.loads(text)["topUps"] if top_up["requestId"] == request_id]
        if found == ["SUCCEEDED"]:
            return
        if found and found != ["PENDING"]:
            seed.fail(f"{entry_id} ended as {found[0]}, so the bank sent nothing to the wallet of {member.email}")
        if time.monotonic() >= deadline:
            seed.fail(f"{entry_id} was still waiting for the bank after {TOP_UP_WAIT_SECONDS} seconds")
        time.sleep(TOP_UP_POLL_SECONDS)


def run(site, data, password, admin, operator):
    seed = Seed(site, password, admin, operator)
    found = problems(data)
    if found:
        seed.fail("the seed data has problems: " + "; ".join(found))

    members = {customer["key"]: join(seed, customer) for customer in data["customers"]}
    for customer in data["customers"]:
        if customer["corp"]:
            open_shop(seed, members[customer["key"]], data["bankName"], customer)
        else:
            link_bank_account(seed, members[customer["key"]], data["bankName"], customer["bankAccountNumber"])

    for top_up in data["topUps"]:
        member = members[top_up["member"]]
        request_id = member.request_id(top_up["id"])
        seed.expect(top_up["id"], member.call("/api/money/money/increase-eda", {
            "requestId": request_id, "targetMembershipId": member.membership_id, "amount": top_up["amount"],
        }), "moneyChangingResultStatus", 0, 1)
        wait_for_the_bank(seed, member, top_up["id"], request_id)
        print(f"seed: {top_up['id']} added {top_up['amount']} to the wallet of {member.email}")

    for remittance in data["remittances"]:
        sender = members[remittance["from"]]
        body = {"requestId": sender.request_id(remittance["id"]), "fromMembershipId": sender.membership_id, "amount": remittance["amount"]}
        if "to" in remittance:
            receiver = members[remittance["to"]]
            receiver.bearer()
            body.update(toMembershipId=receiver.membership_id, remittanceType=0)
            to = receiver.email
        else:
            body.update(toBankName=data["bankName"], toBankAccountNumber=remittance["toBankAccountNumber"], remittanceType=1)
            to = f"the bank account {remittance['toBankAccountNumber']}"
        seed.expect(remittance["id"], sender.call("/api/remittance/remittance/request", body), "remittanceStatus", "COMPLETED")
        print(f"seed: {remittance['id']} sent {remittance['amount']} from {sender.email} to {to}")

    for payment in data["payments"]:
        payer, merchant = members[payment["payer"]], members[payment["merchant"]]
        merchant.bearer()
        seed.expect(payment["id"], payer.call("/api/payment/payment/request", {
            "requestId": payer.request_id(payment["id"]), "requestMembershipId": payer.membership_id,
            "franchiseId": merchant.membership_id, "requestPrice": payment["price"],
        }), "paymentStatus", "PAID", "SETTLED")
        print(f"seed: {payment['id']} paid {payment['price']} from {payer.email} to {merchant.email}")

    for customer in data["customers"]:
        member = members[customer["key"]]
        status, text = member.call("/api/money/money/member-money", {"targetMembershipIds": [member.membership_id]})
        if status != 200:
            seed.fail(f"the balance of {member.email} answered HTTP {status}: {text[:300]}")
        wallets = json.loads(text)
        balance = wallets[0]["balance"] if wallets else 0
        print(f"seed: {member.email}, member {member.membership_id}, balance {balance}")
    print(f"seed: sign in at {seed.site} with an address above and {PASSWORD_KEY} from infra/docker/.env")


def main():
    run(os.environ.get("SEED_WEB_URL", "http://localhost:8090"), load(DATA), password_from(ENV_FILE),
        os.environ.get("SEED_ADMIN_URL", "http://localhost:8091"), operator_from(ENV_FILE))


if __name__ == "__main__":
    main()
