#!/usr/bin/env python3
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

import seed
from sign_in import sign_in

ROLE = "settlement-admin"
REALM = "staff"
CLIENT = "jaypay-settlement-site"
ACCOUNT = "STAFF_SETTLEMENT_MANAGER"
KEYCLOAK_ADMIN_KEY = "KEYCLOAK_ADMIN_PASSWORD"
AUTHORITY = "/api/payment/settlement/payout-authority"
ENVIRONMENT = "local"
EVIDENCE_MAX_AGE_SECONDS = 300
ACTIVATION_ATTEMPTS = 12
ACTIVATION_WAIT_SECONDS = 5
REASON = {"reasonCode": "OTHER", "reason": "Handover of the payout authority on a local stack, by make payout-handover"}


def fail(message):
    sys.exit(f"payout-handover: FAILED: {message}")


def read(reply):
    status, text = reply
    try:
        return status, json.loads(text)
    except ValueError:
        return status, {"error": text[:300]}


class Stack:
    def __init__(self, site, keycloak, username, password, keycloak_password):
        self.site = site.rstrip("/")
        self.keycloak = keycloak.rstrip("/")
        self.username = username
        self.password = password
        self.keycloak_password = keycloak_password
        self.realm_bearer = None
        self.bearer = None

    def send(self, method, url, body=None, token=None, form=None):
        data = None
        if form is not None:
            data = urllib.parse.urlencode(form).encode()
        elif body is not None:
            data = json.dumps(body).encode()
        request = urllib.request.Request(url, method=method, data=data)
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
            fail(f"no answer from {url}: {error.reason}. Is the stack up?")

    def realm_token(self):
        status, answer = read(self.send(
            "POST", f"{self.keycloak}/realms/master/protocol/openid-connect/token",
            form={"grant_type": "password", "client_id": "admin-cli", "username": "admin", "password": self.keycloak_password},
        ))
        if status != 200:
            fail(f"the admin of Keycloak was refused with HTTP {status}, check {KEYCLOAK_ADMIN_KEY}")
        return answer["access_token"]

    def realm(self, method, path, body=None):
        url = f"{self.keycloak}/admin/realms/{REALM}{path}"
        if self.realm_bearer is None:
            self.realm_bearer = self.realm_token()
        status, answer = read(self.send(method, url, body, self.realm_bearer))
        if status == 401:
            self.realm_bearer = self.realm_token()
            status, answer = read(self.send(method, url, body, self.realm_bearer))
        return status, answer

    def role_of(self, change):
        self.realm_bearer = None
        status, _ = self.realm("POST", "/roles", {"name": ROLE})
        if status not in (201, 409):
            fail(f"the realm did not take the role {ROLE}: HTTP {status}")
        status, role = self.realm("GET", f"/roles/{ROLE}")
        if status != 200:
            fail(f"the realm does not answer the role {ROLE}: HTTP {status}")
        status, users = self.realm("GET", f"/users?exact=true&username={urllib.parse.quote(self.username)}")
        if status != 200 or not isinstance(users, list) or len(users) != 1:
            fail(f"the realm does not hold exactly one account {self.username}: HTTP {status}")
        status, answer = self.realm(change, f"/users/{users[0]['id']}/role-mappings/realm", [role])
        if status != 204:
            fail(f"the realm did not change the roles of {self.username}: HTTP {status} {answer.get('error')}")

    def grant(self):
        self.role_of("POST")

    def revoke(self):
        self.role_of("DELETE")

    def site_token(self):
        tokens, refusal = sign_in(self.site, REALM, CLIENT, self.username, self.password)
        if tokens is None:
            fail(f"the account {self.username} was refused at the settlement site ({refusal})")
        return tokens["access_token"]

    def as_admin(self, method, path, body=None):
        url = f"{self.site}{AUTHORITY}{path}"
        if self.bearer is None:
            self.bearer = self.site_token()
        status, answer = read(self.send(method, url, body, self.bearer))
        if status == 401:
            self.bearer = self.site_token()
            status, answer = read(self.send(method, url, body, self.bearer))
        return status, answer

    def authority(self):
        status, answer = self.as_admin("GET", "")
        if status != 200:
            fail(f"GET {AUTHORITY} answered HTTP {status} {answer.get('error')}")
        return answer

    def pause(self):
        return self.as_admin("POST", "/pause", {
            "environment": ENVIRONMENT,
            "evidence": {"stack": "compose", "instancesOfPaymentService": "the one container of the local stack"},
            **REASON,
        })

    def activate(self):
        return self.as_admin("POST", "/activation", {
            "evidenceMaxAgeSeconds": EVIDENCE_MAX_AGE_SECONDS,
            "preflight": {"stack": "compose", "checked": "nothing, a local stack holds no money"},
            "emptyLedgerAccepted": True,
            **REASON,
        })


def refusal(status, answer):
    named = ", ".join(f"{name} {answer[name]}" for name in ("error", "step", "answeredError", "message") if answer.get(name))
    return f"HTTP {status} {named}"


def hand_over(stack, wait=time.sleep, say=print):
    stack.grant()
    try:
        now = stack.authority()
        if now["authority"] == "MONEY":
            say("payout-handover: money-service holds the payout authority already")
            return now
        if now["authority"] == "LEGACY":
            status, answer = stack.pause()
            if status != 200:
                fail(f"the pause was refused: {refusal(status, answer)}")
            say(f"payout-handover: paused as {answer['cutoverId']} with {len(answer['stops'])} open stops")
        for attempt in range(ACTIVATION_ATTEMPTS):
            status, answer = stack.activate()
            if status == 200:
                say(f"payout-handover: money-service enforces its payout control since revision {answer['activationRevision']}")
                return stack.authority()
            if status != 503:
                fail(f"the activation was refused and the authority stays paused: {refusal(status, answer)}")
            say(f"payout-handover: no answer yet ({refusal(status, answer)}), the same activation is sent again")
            if attempt + 1 < ACTIVATION_ATTEMPTS:
                wait(ACTIVATION_WAIT_SECONDS)
        fail("money-service did not answer the activation, the authority stays paused, run make payout-handover again")
    finally:
        stack.revoke()


def main():
    username = seed.setting(seed.ENV_FILE, f"{ACCOUNT}_USERNAME")
    stack = Stack(
        os.environ.get("HANDOVER_SETTLEMENT_URL", "http://localhost:8097"),
        os.environ.get("HANDOVER_KEYCLOAK_URL", "http://localhost:8092"),
        username,
        seed.setting(seed.ENV_FILE, f"{ACCOUNT}_PASSWORD"),
        seed.setting(seed.ENV_FILE, KEYCLOAK_ADMIN_KEY),
    )
    now = hand_over(stack)
    print(f"payout-handover: the authority is {now['authority']}, and {username} no longer holds the role {ROLE}")


if __name__ == "__main__":
    main()
