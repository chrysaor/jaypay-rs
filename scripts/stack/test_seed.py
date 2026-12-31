import base64
import secrets
import copy
import io
import json
import os
import re
import string
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
from contextlib import redirect_stdout
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import business_number
import seed

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
PASSWORD = secrets.token_urlsafe(18)
OPERATOR = "operator"
OPERATOR_PASSWORD = secrets.token_urlsafe(18)

SMALL = {
    "bankName": "Shinhan Bank",
    "customers": [
        {"key": "ann", "name": "Ann Test", "email": "ann@example.com", "address": "Seoul", "corp": False, "bankAccountNumber": "SEED-0000-0001"},
        {"key": "ben", "name": "Ben Test", "email": "ben@example.com", "address": "Busan", "corp": False, "bankAccountNumber": "SEED-0000-0002"},
        {"key": "shop", "name": "Test Shop", "email": "shop@example.com", "address": "Seoul", "corp": True, "bankAccountNumber": "SEED-0000-0003",
         "representativeName": "Sample Representative"},
    ],
    "topUps": [
        {"id": "top-up-1", "member": "ann", "amount": 10000},
        {"id": "top-up-2", "member": "ben", "amount": 3000},
    ],
    "remittances": [
        {"id": "remit-1", "from": "ann", "to": "ben", "amount": 2000},
        {"id": "remit-2", "from": "ben", "toBankAccountNumber": "SEED-0000-0002", "amount": 1000},
    ],
    "payments": [
        {"id": "pay-1", "payer": "ann", "merchant": "shop", "price": 1500},
    ],
}


def jwt(claims):
    def part(value):
        return base64.urlsafe_b64encode(json.dumps(value).encode()).rstrip(b"=").decode()
    return f"{part({'alg': 'none'})}.{part(claims)}.signature"


class FakeStack:
    def __init__(self):
        self.users = {}
        self.members = {}
        self.accounts = {}
        self.balances = {}
        self.money = {}
        self.asked_of_the_bank = {}
        self.refused = set()
        self.bank_refuses = False
        self.remittances = {}
        self.payments = {}
        self.logins = {}
        self.codes = {}
        self.requests = []
        self.callers = set()
        self.lock = threading.Lock()
        self.staff = {OPERATOR: {"password": OPERATOR_PASSWORD, "role": "operator"}}
        self.payments_refused = False
        self.admissions = {}
        self.bank_refuses_the_account_of_a_merchant = False

    def add_user(self, email, password, corp=False):
        member_id = str(len(self.members) + 1)
        self.members[member_id] = {"email": email, "corp": corp}
        self.users[email] = {"password": password, "membershipId": member_id}
        return member_id

    def state(self):
        return copy.deepcopy({
            "members": self.members,
            "accounts": self.accounts,
            "admissions": self.admissions,
            "balances": self.balances,
            "money": self.money,
            "remittances": self.remittances,
            "payments": self.payments,
        })

    def balance_of(self, email):
        return self.balances.get(self.users[email]["membershipId"], 0)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.handle_request("GET")

    def do_POST(self):
        self.handle_request("POST")

    def do_PUT(self):
        self.handle_request("PUT")

    def handle_request(self, method):
        stack = self.server.stack
        url = urllib.parse.urlparse(self.path)
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length).decode() if length else ""
        with stack.lock:
            stack.requests.append((method, url.path))
            if url.path.startswith("/api/"):
                stack.callers.add(self.headers.get("X-JayPay-Service"))
            reply = self.route(stack, method, url, raw)
        status, body = reply[0], reply[1]
        headers = reply[2] if len(reply) > 2 else {}
        payload = body if isinstance(body, str) else json.dumps(body)
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Type", "text/html" if isinstance(body, str) else "application/json")
        self.send_header("Content-Length", str(len(payload.encode())))
        self.end_headers()
        self.wfile.write(payload.encode())

    def signed_in(self, stack):
        header = self.headers.get("Authorization", "")
        if not header.startswith("Bearer "):
            return None
        claims = header.split(" ", 1)[1].split(".")[1]
        return json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4))).get("membership_id")

    def staff_role(self):
        header = self.headers.get("Authorization", "")
        if not header.startswith("Bearer "):
            return None
        claims = header.split(" ", 1)[1].split(".")[1]
        return json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4))).get("role")

    def route(self, stack, method, url, raw):
        base = f"http://127.0.0.1:{self.server.server_port}"
        realm = "staff" if url.path.startswith("/realms/staff/") else "customer"
        oidc = f"/realms/{realm}/protocol/openid-connect"
        if method == "GET" and url.path == f"{oidc}/auth":
            query = urllib.parse.parse_qs(url.query)
            login = str(len(stack.logins) + 1)
            stack.logins[login] = (query["state"][0], query["redirect_uri"][0], realm)
            return 200, f'<form id="kc-form-login" action="{base}/login-actions/authenticate?session={login}" method="post"></form>'
        if method == "POST" and url.path == "/login-actions/authenticate":
            state, callback, realm = stack.logins[urllib.parse.parse_qs(url.query)["session"][0]]
            form = urllib.parse.parse_qs(raw)
            user = (stack.staff if realm == "staff" else stack.users).get(form["username"][0])
            if user is None or user["password"] != form["password"][0]:
                return 200, '<span id="input-error-username">Invalid username or password.</span>'
            code = f"code-{len(stack.codes) + 1}"
            stack.codes[code] = {"role": user["role"]} if realm == "staff" else {"membership_id": user["membershipId"]}
            return 302, "", {"Location": f"{callback}?state={state}&code={code}"}
        if method == "POST" and url.path == f"{oidc}/token":
            return 200, {"access_token": jwt(stack.codes.pop(urllib.parse.parse_qs(raw)["code"][0])), "refresh_token": "refresh"}

        body = json.loads(raw) if raw else {}
        if method == "POST" and url.path == "/api/membership/memberships":
            if body["email"] in stack.users:
                return 409, {"error": "EMAIL_TAKEN", "message": "An account with this email address exists. Sign in with it."}
            if body["corp"]:
                return 403, {"error": "CORPORATE_BY_STAFF", "message": "Sign up without the corporate flag. The staff makes a member corporate."}
            member_id = stack.add_user(body["email"], body["password"])
            return 200, {"membershipId": member_id, "name": body["name"]}
        staff_member = re.fullmatch(r"/api/membership/memberships/(\d+)", url.path)
        if staff_member and method in ("GET", "PUT"):
            if self.staff_role() != "operator":
                return 403, {"error": "FORBIDDEN", "message": "Your account may not do this."}
            member_id = staff_member.group(1)
            if method == "PUT":
                if body.get("reasonCode") != "CUSTOMER_REQUEST" or not body.get("reason"):
                    return 400, {"error": "REVIEW_REASON_REQUIRED", "message": "Send the reason for this action, 1 to 1000 characters."}
                stack.members[member_id]["corp"] = body["corp"]
            return 200, {"membershipId": member_id, "corp": stack.members[member_id]["corp"], "valid": True}

        member = self.signed_in(stack)
        if member is None:
            return 401, {"error": "UNAUTHENTICATED"}

        account = re.fullmatch(r"/api/banking/banking/account/(\d+)", url.path)
        if method == "GET" and account:
            if account.group(1) != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            registered = stack.accounts.get(member)
            return (200, registered[-1]) if registered else (404, "")
        if method == "POST" and url.path == "/api/banking/banking/account/register":
            if body["membershipId"] != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            registered = {"membershipId": member, "bankName": body["bankName"], "bankAccountNumber": body["bankAccountNumber"],
                          "aggregateIdentifier": f"aggregate-{member}-{len(stack.accounts.get(member, [])) + 1}"}
            stack.accounts.setdefault(member, []).append(registered)
            return 200, registered
        admission = re.fullmatch(r"/api/payment/merchants/(\d+)/admission", url.path)
        if method == "PUT" and admission:
            if admission.group(1) != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            asked = {"businessNumber": body["businessNumber"], "representativeName": body["representativeName"]}
            if member in stack.admissions:
                return (200, {"merchantId": member, **asked}) if stack.admissions[member] == asked else (409, {"error": "MERCHANT_ALREADY_ADMITTED"})
            if not stack.members[member]["corp"]:
                return 400, {"error": "INVALID_MERCHANT"}
            if not stack.accounts.get(member):
                return 400, {"error": "NO_BANK_ACCOUNT"}
            if stack.bank_refuses_the_account_of_a_merchant:
                return 400, {"error": "BANK_ACCOUNT_SUSPENDED"}
            if body.get("termsAccepted") is not True:
                return 400, {"error": "TERMS_NOT_ACCEPTED"}
            if asked["businessNumber"] in [earlier["businessNumber"] for earlier in stack.admissions.values()]:
                return 409, {"error": "BUSINESS_NUMBER_TAKEN"}
            stack.admissions[member] = asked
            return 200, {"merchantId": member, **asked}
        if method == "POST" and url.path == "/api/money/money/increase-eda":
            if body["targetMembershipId"] != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            change = {"membershipId": member, "amount": body["amount"]}
            earlier = stack.money.get(body["requestId"])
            if earlier and earlier != change:
                return 409, {"error": "REQUEST_ID_REUSED"}
            if not earlier:
                stack.money[body["requestId"]] = change
                stack.asked_of_the_bank[body["requestId"]] = 0
            return 200, {"moneyChangingRequestId": body["requestId"], "moneyChangingType": 1, "moneyChangingResultStatus": 0, "amount": body["amount"]}
        top_ups = re.fullmatch(r"/api/money/money/top-ups/(\d+)", url.path)
        if method == "GET" and top_ups:
            if top_ups.group(1) != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            listed = []
            for request_id, change in stack.money.items():
                if change["membershipId"] != member:
                    continue
                if request_id in stack.asked_of_the_bank:
                    stack.asked_of_the_bank[request_id] += 1
                    if stack.asked_of_the_bank[request_id] > 1:
                        del stack.asked_of_the_bank[request_id]
                        if stack.bank_refuses:
                            stack.refused.add(request_id)
                        else:
                            stack.balances[member] = stack.balances.get(member, 0) + change["amount"]
                status = "PENDING" if request_id in stack.asked_of_the_bank else "FAILED" if request_id in stack.refused else "SUCCEEDED"
                listed.append({"requestId": request_id, "amount": change["amount"], "status": status, "requestedAt": "2026-12-03T00:00:00Z"})
            if url.query != "size=200":
                return 200, listed
            return 200, {"topUps": listed, "nextBefore": None}
        if method == "POST" and url.path == "/api/remittance/remittance/request":
            if body["fromMembershipId"] != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            request = {key: value for key, value in body.items() if key != "requestId"}
            earlier = stack.remittances.get(body["requestId"])
            if earlier and earlier["request"] != request:
                return 409, {"error": "REQUEST_ID_REUSED"}
            if not earlier:
                status = "FAILED"
                if stack.balances.get(member, 0) >= body["amount"]:
                    stack.balances[member] -= body["amount"]
                    if body["remittanceType"] == 0:
                        stack.balances[body["toMembershipId"]] = stack.balances.get(body["toMembershipId"], 0) + body["amount"]
                    status = "COMPLETED"
                earlier = stack.remittances[body["requestId"]] = {"request": request, "status": status}
            return 200, {"remittanceStatus": earlier["status"]}
        if method == "POST" and url.path == "/api/payment/payment/request":
            if body["requestMembershipId"] != member:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            if stack.payments_refused or body["franchiseId"] not in stack.admissions:
                return 400, {"error": "INVALID_MERCHANT"}
            request = {key: value for key, value in body.items() if key != "requestId"}
            earlier = stack.payments.get(body["requestId"])
            if earlier and earlier["request"] != request:
                return 409, {"error": "REQUEST_ID_REUSED"}
            if not earlier:
                status = "FAILED"
                if stack.balances.get(member, 0) >= body["requestPrice"]:
                    stack.balances[member] -= body["requestPrice"]
                    status = "PAID"
                earlier = stack.payments[body["requestId"]] = {"request": request, "status": status, "paymentId": len(stack.payments) + 1}
            return 200, {"paymentId": earlier["paymentId"], "paymentStatus": earlier["status"]}
        if method == "POST" and url.path == "/api/money/money/member-money":
            if body["targetMembershipIds"] != [member]:
                return 403, {"error": "NOT_YOUR_MEMBERSHIP"}
            return 200, [{"membershipId": member, "balance": stack.balances.get(member, 0)}]
        return 404, {"error": "NOT_FOUND"}


class StackTest(unittest.TestCase):
    def setUp(self):
        self.stack = FakeStack()
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.stack = self.stack
        threading.Thread(target=self.server.serve_forever, args=(0.05,), daemon=True).start()
        self.site = f"http://127.0.0.1:{self.server.server_port}"
        self.poll = seed.TOP_UP_POLL_SECONDS
        seed.TOP_UP_POLL_SECONDS = 0.01

    def tearDown(self):
        seed.TOP_UP_POLL_SECONDS = self.poll
        self.server.shutdown()
        self.server.server_close()

    def seed(self, data=SMALL, password=PASSWORD):
        output = io.StringIO()
        with redirect_stdout(output):
            seed.run(self.site, data, password, self.site, (OPERATOR, OPERATOR_PASSWORD))
        return output.getvalue()


class SeedTest(StackTest):
    def test_a_fresh_stack_gets_the_customers_their_bank_accounts_and_the_balances_of_the_data(self):
        self.seed()

        self.assertEqual(sorted(self.stack.users), ["ann@example.com", "ben@example.com", "shop@example.com"])
        self.assertTrue(all(user["password"] == PASSWORD for user in self.stack.users.values()))
        self.assertEqual({self.stack.members[m]["email"]: [a["bankAccountNumber"] for a in accounts] for m, accounts in self.stack.accounts.items()},
                         {"ann@example.com": ["SEED-0000-0001"], "ben@example.com": ["SEED-0000-0002"], "shop@example.com": ["SEED-0000-0003"]})
        self.assertEqual(self.stack.balance_of("ann@example.com"), 10000 - 2000 - 1500)
        self.assertEqual(self.stack.balance_of("ben@example.com"), 3000 + 2000 - 1000)
        self.assertEqual([p["status"] for p in self.stack.payments.values()], ["PAID"])
        self.assertTrue(self.stack.members[self.stack.users["shop@example.com"]["membershipId"]]["corp"])

    def test_every_call_to_the_api_names_the_seed_as_its_caller(self):
        self.seed()

        self.assertEqual(self.stack.callers, {"seed"})

    def test_a_second_run_leaves_the_same_state(self):
        self.seed()
        first = self.stack.state()

        self.seed()

        self.assertEqual(self.stack.state(), first)

    def test_a_second_run_after_the_settlement_paid_the_merchants_still_passes(self):
        self.seed()
        for payment in self.stack.payments.values():
            payment["status"] = "SETTLED"
        balances = {email: self.stack.balance_of(email) for email in self.stack.users}

        self.seed()

        self.assertEqual({email: self.stack.balance_of(email) for email in self.stack.users}, balances)

    def test_a_second_run_signs_in_instead_of_signing_up_and_registers_no_second_bank_account(self):
        self.seed()
        del self.stack.requests[:]

        self.seed()

        registrations = [path for method, path in self.stack.requests if path == "/api/banking/banking/account/register"]
        self.assertEqual(registrations, [])
        self.assertEqual(len(self.stack.users), 3)

    def test_the_request_ids_name_the_member_so_another_stack_never_meets_them_as_reused(self):
        self.seed()

        ann = self.stack.users["ann@example.com"]["membershipId"]
        self.assertIn(f"seed-{ann}-top-up-1", self.stack.money)
        self.assertIn(f"seed-{ann}-pay-1", self.stack.payments)

    def test_the_output_lists_every_account_with_its_balance_and_never_the_password(self):
        output = self.seed() + self.seed()

        self.assertNotIn(PASSWORD, output)
        self.assertIn("ann@example.com", output)
        self.assertRegex(output, r"ann@example\.com.*6500")
        self.assertIn("SEED_CUSTOMER_PASSWORD", output)

    def test_an_existing_account_with_another_password_stops_the_seed_before_any_money_moves(self):
        self.stack.add_user("ben@example.com", "Another-Pass-99!")

        with self.assertRaises(SystemExit) as stopped, redirect_stdout(io.StringIO()):
            seed.run(self.site, SMALL, PASSWORD, self.site, (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn("ben@example.com", str(stopped.exception.code))
        self.assertNotIn(PASSWORD, str(stopped.exception.code))
        self.assertEqual(self.stack.money, {})

    def test_a_top_up_reaches_the_wallet_only_after_the_bank_sent_the_money(self):
        self.seed()

        asked = [request for request in self.stack.requests if "/money/top-ups/" in str(request)]
        self.assertGreaterEqual(len(asked), 2 * len(SMALL["topUps"]))
        self.assertEqual(self.stack.asked_of_the_bank, {})

    def test_a_top_up_the_bank_refuses_stops_the_seed_and_names_it(self):
        self.stack.bank_refuses = True

        with self.assertRaises(SystemExit) as stopped, redirect_stdout(io.StringIO()):
            seed.run(self.site, SMALL, PASSWORD, self.site, (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn(SMALL["topUps"][0]["id"], str(stopped.exception.code))
        self.assertIn("FAILED", str(stopped.exception.code))
        self.assertEqual(self.stack.balances, {})

    def test_a_merchant_signs_up_like_any_member_and_the_staff_makes_it_corporate(self):
        output = self.seed()

        sign_ups = [request for request in self.stack.requests if request == ("POST", "/api/membership/memberships")]
        shop = self.stack.users["shop@example.com"]["membershipId"]
        self.assertEqual(len(sign_ups), len(SMALL["customers"]))
        self.assertEqual(self.stack.requests.count(("PUT", f"/api/membership/memberships/{shop}")), 1)
        self.assertIn("made shop@example.com corporate", output)
        self.assertNotIn(OPERATOR_PASSWORD, output)

    def test_a_shop_registers_its_account_becomes_corporate_and_is_admitted_in_that_order(self):
        output = self.seed()

        shop = self.stack.users["shop@example.com"]["membershipId"]
        steps = [request for request in self.stack.requests if request in (
            ("POST", "/api/banking/banking/account/register"),
            ("PUT", f"/api/membership/memberships/{shop}"),
            ("PUT", f"/api/payment/merchants/{shop}/admission"),
            ("POST", "/api/payment/payment/request"),
        )]
        self.assertEqual(steps, [("POST", "/api/banking/banking/account/register")] * 3 + [
            ("PUT", f"/api/membership/memberships/{shop}"),
            ("PUT", f"/api/payment/merchants/{shop}/admission"),
            ("POST", "/api/payment/payment/request"),
        ])
        self.assertEqual(self.stack.admissions, {shop: {
            "businessNumber": business_number.of_member(shop), "representativeName": "Sample Representative"}})
        self.assertIn("shop@example.com was admitted as a merchant", output)

    def test_a_second_run_sends_the_same_admission_and_admits_nobody_else(self):
        self.seed()
        first = copy.deepcopy(self.stack.admissions)

        self.seed()

        self.assertEqual(self.stack.admissions, first)
        self.assertEqual(len(first), 1)

    def test_an_admission_the_stack_refuses_stops_the_seed_before_any_money_moves_and_names_why(self):
        self.stack.bank_refuses_the_account_of_a_merchant = True

        with self.assertRaises(SystemExit) as stopped, redirect_stdout(io.StringIO()):
            seed.run(self.site, SMALL, PASSWORD, self.site, (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn("shop@example.com", str(stopped.exception.code))
        self.assertIn("BANK_ACCOUNT_SUSPENDED", str(stopped.exception.code))
        self.assertEqual(self.stack.money, {})

    def test_a_second_run_leaves_a_corporate_member_as_it_is(self):
        self.seed()
        shop = self.stack.users["shop@example.com"]["membershipId"]

        output = self.seed()

        self.assertEqual(self.stack.requests.count(("PUT", f"/api/membership/memberships/{shop}")), 1)
        self.assertIn("shop@example.com is corporate already", output)

    def test_a_staff_account_that_refuses_its_password_stops_the_seed_before_any_money_moves(self):
        self.stack.staff[OPERATOR]["password"] = secrets.token_urlsafe(18)

        with self.assertRaises(SystemExit) as stopped, redirect_stdout(io.StringIO()):
            seed.run(self.site, SMALL, PASSWORD, self.site, (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn("STAFF_OPERATOR_PASSWORD", str(stopped.exception.code))
        self.assertNotIn(OPERATOR_PASSWORD, str(stopped.exception.code))
        self.assertEqual(self.stack.money, {})

    def test_a_payment_the_stack_refuses_stops_the_seed_and_names_it(self):
        self.stack.payments_refused = True

        with self.assertRaises(SystemExit) as stopped, redirect_stdout(io.StringIO()):
            seed.run(self.site, SMALL, PASSWORD, self.site, (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn("pay-1", str(stopped.exception.code))
        self.assertIn("INVALID_MERCHANT", str(stopped.exception.code))

    def test_the_data_file_of_the_repository_seeds_a_stack_and_seeds_it_again_unchanged(self):
        data = seed.load(seed.DATA)
        self.seed(data)
        first = self.stack.state()

        self.seed(data)

        self.assertEqual(self.stack.state(), first)
        self.assertGreaterEqual(len(data["customers"]), 3)
        self.assertTrue(any(customer["corp"] for customer in data["customers"]))
        self.assertTrue(data["payments"] and data["remittances"] and data["topUps"])


class DataTest(unittest.TestCase):
    def broken(self, change):
        data = copy.deepcopy(SMALL)
        change(data)
        return seed.problems(data)

    def test_the_data_file_of_the_repository_has_no_problem(self):
        self.assertEqual(seed.problems(seed.load(seed.DATA)), [])

    def test_an_address_outside_example_com_is_a_problem(self):
        problems = self.broken(lambda data: data["customers"][0].update(email="ann@gmail.com"))

        self.assertTrue(any("ann@gmail.com" in problem for problem in problems), problems)

    def test_an_account_number_that_could_be_real_is_a_problem(self):
        problems = self.broken(lambda data: data["customers"][0].update(bankAccountNumber="110-234-567890"))

        self.assertTrue(any("110-234-567890" in problem for problem in problems), problems)

    def test_a_payment_to_a_member_that_is_not_corporate_is_a_problem(self):
        problems = self.broken(lambda data: data["customers"][2].update(corp=False))

        self.assertTrue(any("pay-1" in problem for problem in problems), problems)

    def test_a_corporate_customer_without_a_representative_and_a_person_with_one_are_problems(self):
        without = self.broken(lambda data: data["customers"][2].pop("representativeName"))
        blank = self.broken(lambda data: data["customers"][2].update(representativeName=" "))
        person = self.broken(lambda data: data["customers"][0].update(representativeName="Ann Test"))

        self.assertTrue(any("shop" in problem and "representativeName" in problem for problem in without), without)
        self.assertTrue(any("shop" in problem and "representativeName" in problem for problem in blank), blank)
        self.assertTrue(any("ann" in problem and "representativeName" in problem for problem in person), person)

    def test_spending_more_than_the_wallet_holds_at_that_point_is_a_problem(self):
        problems = self.broken(lambda data: data["payments"][0].update(price=8001))

        self.assertTrue(any("pay-1" in problem for problem in problems), problems)

    def test_an_unknown_member_and_a_repeated_id_are_problems(self):
        def change(data):
            data["topUps"][1].update(member="nobody")
            data["payments"][0].update(id="top-up-1")

        problems = self.broken(change)

        self.assertTrue(any("nobody" in problem for problem in problems), problems)
        self.assertTrue(any("top-up-1" in problem for problem in problems), problems)

    def test_the_seed_refuses_data_with_a_problem_before_it_sends_a_request(self):
        data = copy.deepcopy(SMALL)
        data["customers"][0]["email"] = "ann@gmail.com"

        with self.assertRaises(SystemExit) as stopped:
            seed.run("http://127.0.0.1:9", data, PASSWORD, "http://127.0.0.1:9", (OPERATOR, OPERATOR_PASSWORD))

        self.assertIn("ann@gmail.com", str(stopped.exception.code))


class PasswordTest(unittest.TestCase):
    def init_env(self, target):
        return subprocess.run([sys.executable, os.path.join(SCRIPTS, "init-env.py"), target],
                              capture_output=True, text=True, check=True).stdout

    def test_init_env_generates_a_seed_password_the_customer_realm_accepts_without_printing_it(self):
        with tempfile.TemporaryDirectory() as folder:
            target = os.path.join(folder, ".env")

            output = self.init_env(target)
            value = seed.password_from(target)

        self.assertGreaterEqual(len(value), 12)
        for group in (string.ascii_uppercase, string.ascii_lowercase, string.digits):
            self.assertTrue(any(character in group for character in value), value)
        self.assertTrue(any(not character.isalnum() for character in value), value)
        self.assertIn("SEED_CUSTOMER_PASSWORD", output)
        self.assertNotIn(value, output)

    def test_init_env_keeps_a_seed_password_that_is_already_set(self):
        with tempfile.TemporaryDirectory() as folder:
            target = os.path.join(folder, ".env")
            with open(target, "w", encoding="utf-8") as handle:
                handle.write(f"SEED_CUSTOMER_PASSWORD={PASSWORD}\n")

            self.init_env(target)

            self.assertEqual(seed.password_from(target), PASSWORD)

    def test_a_missing_seed_password_names_the_script_that_writes_it(self):
        with tempfile.TemporaryDirectory() as folder:
            target = os.path.join(folder, ".env")
            with open(target, "w", encoding="utf-8") as handle:
                handle.write("POSTGRES_PASSWORD=abc\n")

            with self.assertRaises(SystemExit) as stopped:
                seed.password_from(target)

        self.assertIn("init-env.py", str(stopped.exception.code))


if __name__ == "__main__":
    unittest.main()
