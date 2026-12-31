import json
import secrets
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field

import business_number
import sign_in
from traffic import claim, generated_credential, parse

THROTTLED_TRIES = 5
WEB = "http://localhost:8090"
ADMIN = "http://localhost:8091"
KEYCLOAK = "http://localhost:8092"
SETTLEMENT = "http://localhost:8097"
SITES = {"jaypay-admin-console": ADMIN, "jaypay-settlement-site": SETTLEMENT, "jaypay-customer-site": WEB}
TOKEN_LASTS = 40
LISTED_BANK = ("KB Kookmin Bank", "004")
BANK_NOT_LISTED = "Jay Bank"


def sent(method, url, bearer=None, body=None, key=None):
    request = urllib.request.Request(url, data=None if body is None else json.dumps(body).encode(), method=method)
    request.add_header("Accept", "application/json")
    request.add_header("traceparent", f"00-{secrets.token_hex(16)}-{secrets.token_hex(8)}-01")
    for name, value in (("Content-Type", body is not None and "application/json"),
                        ("Authorization", bearer and f"Bearer {bearer}"), ("Idempotency-Key", key)):
        if value:
            request.add_header(name, value)
    for attempt in range(THROTTLED_TRIES):
        try:
            with urllib.request.urlopen(request, timeout=60) as reply:
                return reply.status, parse(reply.read())
        except urllib.error.HTTPError as error:
            if error.code != 429:
                return error.code, parse(error.read())
            time.sleep(2 * (attempt + 1))
    return 429, None


class Unexpected(SystemExit):
    def __init__(self, what, status, answer):
        super().__init__(f"rehearsal: FAILED: {what} answered {status}: {json.dumps(answer)[:1500]}")


@dataclass
class Person:
    realm: str
    client: str
    name: str
    credential: str = field(repr=False)
    tokens: dict | None = field(default=None, repr=False)
    since: float = 0

    def token(self):
        if not self.tokens or time.monotonic() - self.since >= TOKEN_LASTS:
            tokens, refusal = sign_in.sign_in(SITES[self.client], self.realm, self.client, self.name, self.credential)
            if tokens is None:
                raise SystemExit(f"rehearsal: FAILED: {self.name} could not sign in to {self.client}: {refusal}")
            self.tokens, self.since = tokens, time.monotonic()
        return self.tokens["access_token"]

    def at(self, client):
        return Person(self.realm, client, self.name, self.credential)


@dataclass
class Member:
    person: Person
    id: str
    account: str
    bank: str


class People:
    def __init__(self, stack, run):
        self.stack = stack
        self.run = run
        self.joined = 0
        self.credential = generated_credential()
        self.desks = {}

    def staff(self, role, client="jaypay-admin-console"):
        key = (role, client)
        if key not in self.desks:
            self.desks[key] = Person("staff", client, self.stack.setting(f"STAFF_{role}_USERNAME"),
                                     self.stack.setting(f"STAFF_{role}_PASSWORD"))
        return self.desks[key]

    def call(self, person, method, url, body=None, expect=(200,), what=None, key=None):
        status, answer = sent(method, url, person.token() if person else None, body, key)
        if expect is not None and status not in expect:
            raise Unexpected(what or f"{method} {url}", status, answer)
        return status, answer

    def keycloak(self, method, path, body=None):
        form = urllib.parse.urlencode({"grant_type": "password", "client_id": "admin-cli", "username": "admin",
                                       "password": self.stack.setting("KEYCLOAK_ADMIN_PASSWORD")}).encode()
        with urllib.request.urlopen(f"{KEYCLOAK}/realms/master/protocol/openid-connect/token", data=form, timeout=30) as reply:
            bearer = json.load(reply)["access_token"]
        status, answer = sent(method, f"{KEYCLOAK}/admin/realms/staff{path}", bearer, body)
        if status not in (200, 201, 204):
            raise Unexpected(f"Keycloak {method} {path}", status, answer)
        return answer

    def staff_with(self, *roles):
        name = f"rehearsal-{self.run}"
        self.keycloak("POST", "/users", {"username": name, "enabled": True, "firstName": "Rehearsal", "lastName": "Cutover",
                                         "email": f"{name}@staff.jaypay.localhost", "emailVerified": True})
        user = self.keycloak("GET", f"/users?exact=true&username={name}")[0]["id"]
        credential = generated_credential()
        self.keycloak("PUT", f"/users/{user}/reset-password", {"type": "password", "value": credential, "temporary": False})
        self.keycloak("POST", f"/users/{user}/role-mappings/realm", [self.keycloak("GET", f"/roles/{role}") for role in roles])
        return Person("staff", "jaypay-admin-console", name, credential)

    def join(self, kind, bank=LISTED_BANK[0], ending=""):
        self.joined += 1
        email = f"rehearsal-{self.run}-{self.joined}@example.com"
        self.call(None, "POST", f"{WEB}/api/membership/memberships",
                  {"name": f"Rehearsal {kind} {self.joined}", "email": email, "password": self.credential,
                   "address": "Rehearsal", "corp": False}, what=f"the sign-up of {email}")
        person = Person("customer", "jaypay-customer-site", email, self.credential)
        member = Member(person, claim(person.token(), "membership_id"), f"RHS-{self.run}-{self.joined}{ending}", bank)
        self.call(person, "POST", f"{WEB}/api/banking/banking/account/register",
                  {"membershipId": member.id, "bankName": bank, "bankAccountNumber": member.account},
                  what=f"the bank account of {email}")
        return member

    def merchant(self, bank=LISTED_BANK[0], ending=""):
        member = self.join("merchant", bank, ending)
        operator = self.staff("OPERATOR")
        path = f"{ADMIN}/api/membership/memberships/{member.id}"
        _, found = self.call(operator, "GET", path)
        self.call(operator, "PUT", path, {**found, "corp": True, "reasonCode": "CUSTOMER_REQUEST",
                                          "reason": f"The rehearsal {self.run} opens a shop"})
        self.call(member.person, "PUT", f"{WEB}/api/payment/merchants/{member.id}/admission",
                  {"businessNumber": business_number.of_member(member.id),
                   "representativeName": f"Rehearsal Representative {member.id}", "termsAccepted": True},
                  what=f"the admission of merchant {member.id}")
        return member

    def top_up(self, member, amount):
        _, answer = self.call(member.person, "POST", f"{WEB}/api/money/money/increase-eda",
                              {"requestId": f"rehearsal-{secrets.token_hex(8)}", "targetMembershipId": member.id, "amount": amount})
        if answer.get("moneyChangingResultStatus") not in (0, 1):
            raise Unexpected(f"the top-up of {amount}", 200, answer)
        for _ in range(60):
            if self.balance(member) >= amount:
                return
            time.sleep(2)
        raise Unexpected(f"the top-up of {amount} in the wallet", 200, answer)

    def balance(self, member):
        _, wallets = self.call(member.person, "POST", f"{WEB}/api/money/money/member-money", {"targetMembershipIds": [member.id]})
        return next((wallet.get("balance", 0) for wallet in wallets), 0)

    def pay(self, payer, merchant, price):
        _, answer = self.call(payer.person, "POST", f"{WEB}/api/payment/payment/request",
                              {"requestId": f"rehearsal-{secrets.token_hex(8)}", "requestMembershipId": payer.id,
                               "franchiseId": merchant.id, "requestPrice": price})
        if answer.get("paymentStatus") != "PAID":
            raise Unexpected(f"the payment of {price} to merchant {merchant.id}", 200, answer)
        return str(answer["paymentId"])

    def reason(self, what):
        return {"reasonCode": "OTHER", "reason": f"The rehearsal {self.run} {what}", "reference": f"rehearsal-{self.run}"}
