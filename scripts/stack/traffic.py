#!/usr/bin/env python3
import argparse
import base64
import datetime
import json
import os
import random
import secrets
import string
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

import business_number
import compose_probe
import sign_in

BANK = "Shinhan Bank"
SETTLE_POLL_SECONDS = 15
TOKEN_REFRESH_SECONDS = 40
SAME_REQUEST_TRIES = 4
SAME_REQUEST_WAIT = 2
THROTTLE_TRIES = 6
LONGEST_RUN_SECONDS = 7 * 86400
FASTEST_RATE = 50
REVIEW_REASON_CODE = "CONFIRMED_WITH_THE_OTHER_SIDE"
REFUSED_ONLY_AT_THE_TRANSFER = ("-refused-limit-exceeded", "-refused-bank-error", "-refused-other", "-suspended-later")
REFUSED_BUT_MOVED = "-refused-moved"
PAYS_LATE = "-pays-late"

TOP_UP_STATES = {0: "PENDING", 1: "SUCCEEDED", 2: "FAILED", 3: "ROLLBACK_UNCONFIRMED"}
STORED_STATES = {
    "PENDING",
    "SUCCEEDED",
    "FAILED",
    "ROLLBACK_UNCONFIRMED",
    "REQUESTED",
    "DEBITED",
    "TRANSFERRING",
    "COMPLETED",
    "REFUNDING",
    "REFUNDED",
    "PAID",
    "SETTLED",
}
OPEN_TOP_UP = {"PENDING", "ROLLBACK_UNCONFIRMED"}
OPEN_REMITTANCE = {"REQUESTED", "DEBITED", "TRANSFERRING", "REFUNDING"}
SENDER_PAID = {"COMPLETED", "DEBITED", "TRANSFERRING", "REFUNDING"}
PAYER_PAID = {"PAID", "SETTLED"}
UNKNOWN_EFFECT = {"REQUESTED"}

ANY = None
PAYOUTS_TO_HANDLE = ("NEEDS_REVIEW", "PAID_DESPITE_REFUSAL", "CLOSED_BUT_PAID")
PAGE_SIZE = 200
PAYOUTS_START_AT_HOUR = 9
SATURDAY = 5
WAITS_FOR_ITS_FIRST_PAYOUT = "NOT_TRIED"
PAYOUT_DAY_NOT_COME = "PAYOUT_DAY_NOT_COME"
WAITS_THAT_HOLD = {"ACCOUNT_NOT_REGISTERED"}
EXPLAINS = {
    "top_up_bank_refuses": {},
    "top_up_bank_no_answer": {"top_up": OPEN_TOP_UP},
    "send_more_than_held": {},
    "send_to_bank_refused": {},
    "send_to_bank_no_answer": {"remittance": OPEN_REMITTANCE, "remittance_review": ANY},
    "send_to_bank_uncancellable": {"remittance": OPEN_REMITTANCE, "remittance_review": ANY},
    "pay_more_than_held": {},
    "send_to_bank_refused_with_code": {},
    "send_to_bank_refused_but_moved": {"remittance": OPEN_REMITTANCE, "remittance_review": {"BANK_ANSWER_MISMATCH"}},
    "send_to_bank_paid_late": {"remittance": OPEN_REMITTANCE, "remittance_review": ANY},
    "pay_refused_payout_account": {"unpaid_payment": ANY},
    "pay_refused_with_code_payout_account": {"unpaid_payment": ANY},
    "pay_unanswered_payout_account": {"unpaid_payment": ANY, "payout": {"NEEDS_REVIEW"}},
    "pay_refused_but_moved_payout_account": {"unpaid_payment": ANY, "payout": {"PAID_DESPITE_REFUSAL"}, "merchant_mismatch": ANY},
    "pay_late_paid_payout_account": {"unpaid_payment": ANY, "payout": {"NEEDS_REVIEW", "CLOSED_BUT_PAID"}, "merchant_mismatch": ANY},
    "pay_merchant_without_account": {},
    "pay_switched_off_merchant": {"unpaid_payment": ANY},
}

PLANNED = {
    "refund": "no scenario refunds a payment yet",
    "refund_over_the_daily_limit": "no scenario asks for a refund over the limit of a day yet",
    "webhook_delivery": "no scenario registers a webhook endpoint yet",
    "checkout_session": "the gateway routes no endpoint of the API keys and the checkout sessions on this branch",
    "settlement_site_action": "no scenario asks for an action that waits for approval on the settlement site yet",
}


class ConfigError(Exception):
    pass


def admission_of(membership_id):
    return {
        "businessNumber": business_number.of_member(membership_id),
        "representativeName": f"Traffic Representative {membership_id}",
        "termsAccepted": True,
    }


@dataclass
class Config:
    rate: float
    duration: float
    seed: int
    fault_share: float
    settle_timeout: float
    ops_per_member: int
    customers: int
    merchants: int
    amounts: dict
    normal: dict
    faults: dict


@dataclass
class Op:
    kind: str
    request_id: str
    member: str
    amount: int
    to_member: str = None
    to_bank: str = None
    merchant: str = None
    fault: str = None
    answer: str = None


@dataclass
class Scenario:
    fault: bool
    run: object


def number(raw, name, low, high, kind=float):
    value = raw.get(name)
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not low <= value <= high:
        raise ConfigError(f"{name} is {value!r}, not a number from {low} to {high}")
    return kind(value)


def weights(raw, name, fault):
    table = raw.get(name)
    if not isinstance(table, dict):
        raise ConfigError(f"{name} is not a table of scenario weights")
    for scenario, weight in table.items():
        if scenario in PLANNED:
            raise ConfigError(f"{scenario} cannot run yet: {PLANNED[scenario]}")
        if scenario not in SCENARIOS:
            raise ConfigError(f"{scenario} in {name} is no scenario, the scenarios are {', '.join(sorted(SCENARIOS))}")
        if SCENARIOS[scenario].fault != fault:
            raise ConfigError(f"{scenario} belongs in {'faults' if SCENARIOS[scenario].fault else 'normal'}, not in {name}")
        if isinstance(weight, bool) or not isinstance(weight, (int, float)) or weight < 0:
            raise ConfigError(f"the weight of {scenario} is {weight!r}, not a number of 0 or more")
    return {scenario: float(weight) for scenario, weight in table.items() if weight > 0}


def load_config(raw, overrides):
    raw = {**raw, **{name: value for name, value in overrides.items() if value is not None}}
    amounts = raw.get("amounts")
    if not isinstance(amounts, dict) or any(not isinstance(amounts.get(name), int) or amounts[name] <= 0 for name in ("top_up", "send", "send_to_bank", "price")):
        raise ConfigError("amounts needs whole numbers above 0 for top_up, send, send_to_bank and price")
    config = Config(
        rate=number(raw, "rate", 0.001, FASTEST_RATE),
        duration=number(raw, "duration", 1, LONGEST_RUN_SECONDS),
        seed=number(raw, "seed", 0, 2**63, int),
        fault_share=number(raw, "fault_share", 0, 1),
        settle_timeout=number(raw, "settle_timeout", 1, 86400),
        ops_per_member=number(raw, "ops_per_member", 2, 45, int),
        customers=number(raw, "customers", 2, 1000, int),
        merchants=number(raw, "merchants", 1, 100, int),
        amounts=amounts,
        normal=weights(raw, "normal", False),
        faults=weights(raw, "faults", True),
    )
    if not config.normal:
        raise ConfigError("normal needs at least one scenario with a weight above 0")
    return config


def choose(rng, table):
    names = sorted(table)
    return rng.choices(names, weights=[table[name] for name in names])[0]


def pick(rng, config):
    if config.faults and rng.random() < config.fault_share:
        return choose(rng, config.faults)
    return choose(rng, config.normal)


def expected_balances(ops, statuses):
    balances = {}
    uncertain = {}

    def add(member, amount):
        balances[member] = balances.get(member, 0) + amount

    def unsure(member, request_id):
        uncertain.setdefault(member, []).append(request_id)

    for op in ops:
        for member in (op.member, op.to_member, op.merchant):
            if member is not None:
                add(member, 0)
        status = statuses.get(op.request_id)
        if status is None:
            if op.answer is None or op.answer in STORED_STATES:
                unsure(op.member, op.request_id)
                if op.to_member is not None:
                    unsure(op.to_member, op.request_id)
            continue
        if status in UNKNOWN_EFFECT:
            unsure(op.member, op.request_id)
            if op.to_member is not None:
                unsure(op.to_member, op.request_id)
            continue
        if op.kind == "top_up" and status == "SUCCEEDED":
            add(op.member, op.amount)
        elif op.kind == "remittance" and status in SENDER_PAID:
            add(op.member, -op.amount)
            if op.to_member is not None and status == "COMPLETED":
                add(op.to_member, op.amount)
        elif op.kind == "payment" and status in PAYER_PAID:
            add(op.member, -op.amount)
    return balances, uncertain


def fits(leftover, fault):
    allowed = EXPLAINS.get(fault, {}) if fault else {}
    kind = leftover["kind"]
    return kind in allowed and (allowed[kind] is ANY or leftover.get("state") in allowed[kind])


def explain(leftovers, ops):
    by_request = {op.request_id: op for op in ops}
    explained, unexplained = [], []
    for leftover in leftovers:
        if "merchant" in leftover:
            candidates = [op.fault for op in ops if op.merchant == leftover["merchant"] and op.fault]
        else:
            op = by_request.get(leftover.get("request_id"))
            candidates = [op.fault] if op is not None and op.fault else []
        fault = next((fault for fault in candidates if fits(leftover, fault)), None)
        if fault:
            explained.append({**leftover, "fault": fault})
        else:
            unexplained.append(leftover)
    return explained, unexplained


def earliest_payout(paid_at, zone):
    day = paid_at.astimezone(zone).date() + datetime.timedelta(days=1)
    while day.weekday() >= SATURDAY:
        day += datetime.timedelta(days=1)
    return datetime.datetime.combine(day, datetime.time(PAYOUTS_START_AT_HOUR), zone)


def paid_at(leftover):
    try:
        return datetime.datetime.fromisoformat(str(leftover.get("paid_at")).replace("Z", "+00:00"))
    except ValueError:
        return None


def held_for_a_batch(leftovers, waits, now, zone):
    held, rest = [], []
    for leftover in leftovers:
        paid = paid_at(leftover) if waits is not None and leftover["kind"] == "unpaid_payment" and leftover.get("state") == WAITS_FOR_ITS_FIRST_PAYOUT else None
        if paid is None:
            rest.append(leftover)
        elif now < earliest_payout(paid, zone):
            held.append({**leftover, "wait": PAYOUT_DAY_NOT_COME})
        elif waits.get(leftover.get("payee")) in WAITS_THAT_HOLD:
            held.append({**leftover, "wait": waits[leftover["payee"]]})
        elif leftover.get("payee") in waits:
            rest.append({**leftover, "state": f"{leftover['state']}, {waits[leftover['payee']]}"})
        else:
            rest.append(leftover)
    return held, rest


def seen_at(mismatch):
    try:
        return datetime.datetime.fromisoformat(str(mismatch.get("firstSeenAt")).replace("Z", "+00:00"))
    except ValueError:
        return None


def verdict(ledger, mismatches, wallets, expected, uncertain, explained, unexplained, injected, members, answers=(), since=None, for_a_batch=()):
    checks = []
    if ledger is None:
        checks.append({"name": "ledger", "ok": False, "detail": "the ledger reconciliation could not be read"})
    else:
        held = {name: ledger.get(name) for name in ("difference", "unbalancedEntries", "mismatchedWalletCount")}
        checks.append({"name": "ledger", "ok": all(value == 0 for value in held.values()), "detail": {**held, "mismatchedWallets": ledger.get("mismatchedWallets", [])}})
    open_mismatches = [{**mismatch, "ofThisRun": mismatch.get("merchantId") in members} for mismatch in mismatches or []]
    started = seen_at({"firstSeenAt": since}) if since else None
    earlier = [mismatch for mismatch in open_mismatches if started and seen_at(mismatch) and seen_at(mismatch) < started]
    found = [mismatch for mismatch in open_mismatches if mismatch not in earlier]
    checks.append({"name": "merchant reconciliation", "ok": mismatches is not None and not found, "detail": {"found by the run": found, "open before the run": earlier} if mismatches is not None else "the reconciliation of the merchants could not be read"})
    differ = [
        {"membershipId": member, "expected": balance, "found": wallets.get(member, 0)}
        for member, balance in sorted(expected.items())
        if member not in uncertain and wallets.get(member, 0) != balance
    ]
    judged = sum(1 for member in expected if member not in uncertain)
    checks.append({"name": "wallets", "ok": not differ, "detail": {"judged": judged, "differ": differ, "not judged": uncertain}})
    by_fault = {}
    for item in explained:
        by_fault.setdefault(item["fault"], set()).add(item.get("request_id", item["id"]))
    over = {fault: {"injected": injected.get(fault, 0), "leftOver": len(requests)} for fault, requests in by_fault.items() if len(requests) > injected.get(fault, 0)}
    checks.append({"name": "leftovers", "ok": not unexplained and not over, "detail": {"unexplained": unexplained, "more than injected": over}})
    checks.append({"name": "answers", "ok": not answers, "detail": list(answers)[:50]})
    by_wait = {}
    for item in for_a_batch:
        by_wait[item["wait"]] = by_wait.get(item["wait"], 0) + 1
    return {
        "ok": all(check["ok"] for check in checks),
        "checks": checks,
        "leftovers": {"explained": len(explained), "unexplained": len(unexplained), "injected": injected, "explainedByFault": {fault: len(requests) for fault, requests in by_fault.items()}, "heldForABatch": by_wait},
    }


def summary_of(check):
    detail = check["detail"]
    name = check["name"]
    if isinstance(detail, str):
        return detail
    if name == "ledger":
        return f"difference {detail['difference']}, unbalanced entries {detail['unbalancedEntries']}, mismatched wallets {detail['mismatchedWalletCount']}"
    if name == "merchant reconciliation":
        found = "; ".join(f"merchant {item.get('merchantId')} {item.get('equation')} expected {item.get('expected')} found {item.get('found')}" for item in detail["found by the run"])
        return f"{found or 'no mismatch found by the run'}, {len(detail['open before the run'])} open before the run"
    if name == "wallets":
        text = f"{detail['judged']} judged, {len(detail['not judged'])} not judged"
        return text + "".join(f"; member {item['membershipId']} expected {item['expected']} found {item['found']}" for item in detail["differ"])
    if name == "leftovers":
        text = f"{len(detail['unexplained'])} unexplained"
        text += "".join(f"; {item['kind']} {item['id']} {item.get('state')} request {item.get('request_id')}" for item in detail["unexplained"])
        return text + "".join(f"; {fault} left {counts['leftOver']} for {counts['injected']} injected" for fault, counts in detail["more than injected"].items())
    return f"{len(detail)} unexpected" + "".join(f"; {item}" for item in detail[:10])


def render(report):
    lines = [f"{'':4}  {'check':24}  detail"]
    for check in report["checks"]:
        lines.append(f"{'ok' if check['ok'] else 'FAIL':4}  {check['name']:24}  {summary_of(check)}")
    leftovers = report["leftovers"]
    lines.append(f"leftovers explained by an injected fault: {leftovers['explained']}, by fault {json.dumps(leftovers['explainedByFault'], sort_keys=True)}")
    lines.append(f"faults injected: {json.dumps(leftovers['injected'], sort_keys=True)}")
    lines.append(f"paid payments held for a batch: {json.dumps(leftovers['heldForABatch'], sort_keys=True)}")
    lines.append("PASSED" if report["ok"] else "FAILED")
    return "\n".join(lines)


def named_answer(status, reply):
    if status in (400, 409, 422, 503) and isinstance(reply, dict) and reply.get("error"):
        return reply["error"]
    return None


def sent_until_answered(send, wait=time.sleep):
    repeats = 0
    while True:
        status, reply = send()
        if status != 503 or not isinstance(reply, dict) or not reply.get("error") or repeats + 1 >= SAME_REQUEST_TRIES:
            return status, reply, repeats
        repeats += 1
        wait(SAME_REQUEST_WAIT * repeats)


def generated_credential():
    classes = (string.ascii_uppercase, string.ascii_lowercase, string.digits, "!@#%")
    return "".join(secrets.choice(chars) for chars in classes) + secrets.token_hex(8)


def claim(access, name):
    payload = access.split(".")[1]
    return json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4))).get(name)


@dataclass
class Member:
    membership_id: str
    email: str
    kind: str
    tokens: dict
    since: float
    touches: int = 0
    funded: bool = False
    estimate: int = 0


@dataclass
class Http:
    timeout: float = 30
    throttled: int = 0

    def call(self, method, url, bearer=None, body=None):
        data = None if body is None else json.dumps(body).encode()
        for attempt in range(THROTTLE_TRIES):
            request = urllib.request.Request(url, data=data, method=method)
            request.add_header("Accept", "application/json")
            request.add_header("X-JayPay-Service", "traffic")
            request.add_header("traceparent", f"00-{secrets.token_hex(16)}-{secrets.token_hex(8)}-01")
            if data is not None:
                request.add_header("Content-Type", "application/json")
            if bearer:
                request.add_header("Authorization", f"Bearer {bearer}")
            try:
                with urllib.request.urlopen(request, timeout=self.timeout) as reply:
                    return reply.status, parse(reply.read())
            except urllib.error.HTTPError as error:
                if error.code == 429 and attempt + 1 < THROTTLE_TRIES:
                    self.throttled += 1
                    time.sleep(2 * (attempt + 1))
                    continue
                return error.code, parse(error.read())
            except (urllib.error.URLError, TimeoutError, OSError) as error:
                return 0, str(error)
        return 429, None


def parse(raw):
    try:
        return json.loads(raw.decode() or "null")
    except ValueError:
        return raw.decode(errors="replace")[:200]


DESKS = {
    "admin": ("jaypay-admin-console", "STAFF_OPERATOR"),
    "settlement": ("jaypay-settlement-site", "STAFF_SETTLEMENT_MANAGER"),
}

STAFF_SETTINGS = {f"{account}_{part}" for _, account in DESKS.values() for part in ("USERNAME", "PASSWORD")}


def staff_desk(path):
    return "settlement" if path.startswith("/payment/settlement/") else "admin"


@dataclass
class Desk:
    site: str
    client: str
    name: str
    credential: str
    tokens: dict | None = None
    since: float = 0


class Traffic:
    def __init__(self, config, args):
        self.config = config
        self.rng = random.Random(config.seed)
        self.http = Http()
        self.web = args.web.rstrip("/")
        self.admin = args.admin.rstrip("/")
        self.money_url = args.money_url
        self.compose_project = args.compose_project
        try:
            self.zone = ZoneInfo(args.business_zone)
        except (ZoneInfoNotFoundError, ValueError) as unknown:
            raise ConfigError(f"--business-zone is {args.business_zone!r}, which names no time zone") from unknown
        self.run_id = f"{time.strftime('%Y%m%d%H%M%S')}-{secrets.token_hex(3)}"
        self.credential = generated_credential()
        sites = {"admin": self.admin, "settlement": args.settlement.rstrip("/")}
        self.desks = {}
        environment = os.environ
        for desk, (client, account) in DESKS.items():
            name = environment.get(f"{account}_USERNAME") or args.env.get(f"{account}_USERNAME")
            credential = environment.get(f"{account}_PASSWORD") or args.env.get(f"{account}_PASSWORD")
            if not name or not credential:
                raise ConfigError(f"{account}_USERNAME and {account}_PASSWORD must be set, or --env-file must hold them")
            self.desks[desk] = Desk(sites[desk], client, name, credential)
        self.joined = 0
        self.members = {}
        self.pools = {}
        self.ops = []
        self.counts = {}
        self.answers = []
        self.sent_again = 0
        self.started_at = datetime.datetime.now(datetime.timezone.utc).isoformat()

    def log(self, message):
        print(f"traffic {self.run_id}: {message}", file=sys.stderr, flush=True)

    def unexpected(self, what, status, body):
        self.answers.append({"call": what, "status": status, "body": body if isinstance(body, (str, type(None))) else json.dumps(body)[:200]})

    def refreshed(self, site, realm, client_id, tokens):
        form = urllib.parse.urlencode({"client_id": client_id, "grant_type": "refresh_token", "refresh_token": tokens.get("refresh_token", "")}).encode()
        try:
            with urllib.request.urlopen(f"{site}/realms/{realm}/protocol/openid-connect/token", data=form, timeout=30) as reply:
                return json.load(reply)
        except (urllib.error.URLError, OSError, ValueError):
            return None

    def staff(self, desk="admin"):
        at = self.desks[desk]
        if at.tokens and time.monotonic() - at.since < TOKEN_REFRESH_SECONDS:
            return at.tokens["access_token"]
        tokens = at.tokens and self.refreshed(at.site, "staff", at.client, at.tokens)
        if not tokens:
            tokens, refusal = sign_in.sign_in(at.site, "staff", at.client, at.name, at.credential)
            if tokens is None:
                raise ConfigError(f"the staff account of the {desk} site could not sign in: {refusal}")
        at.tokens, at.since = tokens, time.monotonic()
        return tokens["access_token"]

    def access(self, member):
        if time.monotonic() - member.since >= TOKEN_REFRESH_SECONDS:
            tokens = self.refreshed(self.web, "customer", "jaypay-customer-site", member.tokens)
            if not tokens:
                tokens, refusal = sign_in.sign_in(self.web, "customer", "jaypay-customer-site", member.email, self.credential)
                if tokens is None:
                    raise ConfigError(f"{member.email} could not sign in: {refusal}")
            member.tokens, member.since = tokens, time.monotonic()
        return member.tokens["access_token"]

    def as_member(self, member, method, path, body=None):
        return self.http.call(method, f"{self.web}/api{path}", self.access(member), body)

    def asks(self, member, path, body):
        status, reply, repeats = sent_until_answered(lambda: self.as_member(member, "POST", path, body))
        self.sent_again += repeats
        return status, reply

    def as_staff(self, method, path, body=None):
        desk = staff_desk(path)
        return self.http.call(method, f"{self.desks[desk].site}/api{path}", self.staff(desk), body)

    def reason(self, what):
        return {"reasonCode": REVIEW_REASON_CODE, "reason": f"The traffic run {self.run_id} {what}", "reference": f"traffic-{self.run_id}"}

    def join(self, kind):
        self.joined += 1
        email = f"traffic-{self.run_id}-{self.joined}@example.com"
        body = {"name": f"Traffic {kind} {self.joined}", "email": email, "password": self.credential, "address": "Traffic", "corp": False}
        status, reply = self.http.call("POST", f"{self.web}/api/membership/memberships", None, body)
        if status != 200:
            raise ConfigError(f"the sign-up of {email} answered {status}: {reply}")
        tokens, refusal = sign_in.sign_in(self.web, "customer", "jaypay-customer-site", email, self.credential)
        if tokens is None:
            raise ConfigError(f"{email} could not sign in: {refusal}")
        member = Member(claim(tokens["access_token"], "membership_id"), email, kind, tokens, time.monotonic())
        self.members[member.membership_id] = member
        suffix = {
            "refused": "-refused",
            "processing": "-processing",
            "merchant_refused": "-refused",
            "merchant_processing": "-processing",
            "merchant_refused_code": self.refused_with_a_code(),
            "merchant_refused_moved": REFUSED_BUT_MOVED,
            "merchant_pays_late": PAYS_LATE,
        }.get(kind, "")
        registers = kind != "merchant_without_account"
        if registers:
            account = {"membershipId": member.membership_id, "bankName": BANK, "bankAccountNumber": f"TRF-{self.run_id}-{self.joined}{suffix}"}
            status, reply = self.as_member(member, "POST", "/banking/banking/account/register", account)
            if status != 200:
                raise ConfigError(f"the bank account of {email} answered {status}: {reply}")
        if kind.startswith("merchant"):
            self.make_corporate(member)
            if registers:
                self.admit(member)
        return member

    def admit(self, member):
        status, reply = self.as_member(member, "PUT", f"/payment/merchants/{member.membership_id}/admission", admission_of(member.membership_id))
        if status != 200:
            raise ConfigError(f"the admission of {member.email} as a merchant answered {status}: {reply}")

    def make_corporate(self, member):
        path = f"/membership/memberships/{member.membership_id}"
        status, found = self.as_staff("GET", path)
        if status != 200:
            raise ConfigError(f"the staff lookup of {member.email} answered {status}: {found}")
        changed = {**found, "corp": True, "reasonCode": "CUSTOMER_REQUEST", "reason": f"The traffic run {self.run_id} opens a shop"}
        status, reply = self.as_staff("PUT", path, changed)
        if status != 200:
            raise ConfigError(f"making {member.email} corporate answered {status}: {reply}")

    def pool(self, kind, size=1):
        members = [member for member in self.pools.setdefault(kind, []) if member.touches < self.config.ops_per_member or kind.startswith("merchant")]
        while len(members) < size:
            members.append(self.join(kind))
        self.pools[kind] = members
        return members

    def touch(self, *members):
        for member in members:
            member.touches += 1

    def record(self, op):
        self.ops.append(op)
        return op

    def customer(self, need=0, besides=None):
        candidates = [member for member in self.pool("customer", self.config.customers) if member is not besides]
        member = self.rng.choice(candidates)
        if need and member.estimate < need:
            member.estimate = self.balance(member)
            if member.estimate < need:
                self.top_up(member, None)
                return None
        return member

    def balance(self, member):
        status, reply = self.as_member(member, "POST", "/money/money/member-money", {"targetMembershipIds": [member.membership_id]})
        if status != 200 or not isinstance(reply, list):
            self.unexpected("the balance", status, reply)
            return 0
        return next((wallet.get("balance", 0) for wallet in reply), 0)

    def top_up(self, member, fault):
        amount = self.config.amounts["top_up"]
        op = self.record(Op("top_up", f"traffic-{secrets.token_hex(8)}", member.membership_id, amount, fault=fault))
        self.touch(member)
        status, reply = self.asks(member, "/money/money/increase-eda", {"requestId": op.request_id, "targetMembershipId": member.membership_id, "amount": amount})
        if status == 200 and isinstance(reply, dict):
            op.answer = TOP_UP_STATES.get(reply.get("moneyChangingResultStatus"), "UNKNOWN")
            if op.answer == "SUCCEEDED":
                member.funded = True
                member.estimate += amount
        elif named_answer(status, reply):
            op.answer = named_answer(status, reply)
        else:
            self.unexpected("the top-up", status, reply)
        return op

    def remit(self, sender, amount, fault, to_member=None, to_bank=None):
        op = self.record(Op("remittance", f"traffic-{secrets.token_hex(8)}", sender.membership_id, amount, to_member=to_member.membership_id if to_member else None, to_bank=to_bank, fault=fault))
        self.touch(sender, *([to_member] if to_member else []))
        body = {"requestId": op.request_id, "fromMembershipId": sender.membership_id, "amount": amount}
        if to_member:
            body.update(toMembershipId=to_member.membership_id, remittanceType=0)
        else:
            body.update(toBankName=BANK, toBankAccountNumber=to_bank, remittanceType=1)
        status, reply = self.asks(sender, "/remittance/remittance/request", body)
        if isinstance(reply, dict) and reply.get("remittanceStatus"):
            op.answer = reply["remittanceStatus"]
            if op.answer in SENDER_PAID:
                sender.estimate -= amount
            if to_member and op.answer == "COMPLETED":
                to_member.estimate += amount
        elif named_answer(status, reply):
            op.answer = named_answer(status, reply)
        else:
            self.unexpected("the remittance", status, reply)
        return op

    def pay(self, payer, merchant, price, fault):
        op = self.record(Op("payment", f"traffic-{secrets.token_hex(8)}", payer.membership_id, price, merchant=merchant.membership_id, fault=fault))
        self.touch(payer)
        body = {"requestId": op.request_id, "requestMembershipId": payer.membership_id, "franchiseId": merchant.membership_id, "requestPrice": price}
        status, reply = self.asks(payer, "/payment/payment/request", body)
        if isinstance(reply, dict) and reply.get("paymentStatus"):
            op.answer = reply["paymentStatus"]
            if op.answer in PAYER_PAID:
                payer.estimate -= price
        elif named_answer(status, reply):
            op.answer = named_answer(status, reply)
        else:
            self.unexpected("the payment", status, reply)
        return op

    def refused_with_a_code(self):
        return self.rng.choice(REFUSED_ONLY_AT_THE_TRANSFER)

    def bank_account(self, suffix=""):
        return f"TRF-{self.run_id}-out-{secrets.token_hex(3)}{suffix}"

    def merchant(self, kind):
        merchants = self.pool(kind, self.config.merchants if kind == "merchant" else 1)
        return self.rng.choice(merchants)

    def switched_off_merchant(self):
        if "merchant_switched_off" not in self.pools:
            merchant = self.pool("merchant_switched_off")[0]
            payer = self.customer(self.config.amounts["price"])
            while payer is None:
                payer = self.customer(self.config.amounts["price"])
            self.pay(payer, merchant, self.config.amounts["price"], "pay_switched_off_merchant")
            body = {"feeRateBasisPoints": 300, "merchantStatus": "SUSPENDED", **self.reason("switches a shop off")}
            status, reply = self.as_staff("PUT", f"/payment/merchants/{merchant.membership_id}", body)
            if status != 200:
                self.unexpected("switching a merchant off", status, reply)
        return self.pools["merchant_switched_off"][0]

    def run(self):
        started = time.monotonic()
        interval = 1 / self.config.rate
        next_at = started
        self.log(f"runs {self.config.duration:g} seconds at {self.config.rate:g} scenarios a second, seed {self.config.seed}")
        while time.monotonic() - started < self.config.duration:
            name = pick(self.rng, self.config)
            self.counts[name] = self.counts.get(name, 0) + 1
            SCENARIOS[name].run(self)
            next_at += interval
            time.sleep(max(0, next_at - time.monotonic()))
        self.log(f"stopped after {sum(self.counts.values())} scenarios, {self.http.throttled} answers of 429 waited for, {self.sent_again} requests sent again after a 503 that asked for it")

    def internal(self, path):
        if self.money_url:
            return self.http.call("GET", f"{self.money_url.rstrip('/')}{path}")
        if not self.compose_project:
            return 0, "neither --money-url nor --compose-project names how to reach money-service"
        out = subprocess.run(
            compose_probe.command(f"http://money-service:8080{path}", self.compose_project),
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            check=False,
        )
        body, _, status = out.stdout.rpartition("\n")
        return (int(status) if status.isdigit() else 0), parse(body.encode())

    def listed(self, path):
        status, reply = self.as_staff("GET", path)
        if status != 200:
            self.unexpected(f"GET {path}", status, reply)
            return None
        return reply

    def every(self, path, name, cursor):
        first = f"{path}{'&' if '?' in path else '?'}size={PAGE_SIZE}"
        rows, asked = [], first
        while True:
            page = self.listed(asked)
            if not page:
                return rows
            rows.extend(page[name])
            following = page[f"next{cursor.capitalize()}"]
            if following is None:
                return rows
            asked = f"{first}&{cursor}={following}"

    def payouts(self, status_name):
        return self.every(f"/payment/settlement/payouts?status={status_name}", "payouts", "before")

    def gather(self):
        statuses, leftovers, payments = {}, [], {}
        mine = set(self.members)
        requests = {op.request_id for op in self.ops}
        customers = {op.member for op in self.ops} | {op.to_member for op in self.ops if op.to_member}
        for member in sorted(customers):
            for item in self.every(f"/money/money/top-ups/{member}", "topUps", "before"):
                statuses[item["requestId"]] = item["status"]
                if item["requestId"] in requests and item["status"] in OPEN_TOP_UP:
                    leftovers.append({"kind": "top_up", "id": item["requestId"], "request_id": item["requestId"], "state": item["status"]})
            for item in self.every(f"/remittance/remittance/{member}", "remittances", "before"):
                statuses[item["requestId"]] = item["remittanceStatus"]
                if item["requestId"] in requests and item["remittanceStatus"] in OPEN_REMITTANCE:
                    leftovers.append({"kind": "remittance", "id": item["remittanceId"], "request_id": item["requestId"], "state": item["remittanceStatus"]})
            for item in self.every(f"/payment/payment/history/{member}", "payments", "before"):
                statuses[item["requestId"]] = item["paymentStatus"]
                payments[str(item["paymentId"])] = item["requestId"]
                if item["requestId"] in requests and item["paymentStatus"] == "REQUESTED":
                    leftovers.append({"kind": "payment", "id": str(item["paymentId"]), "request_id": item["requestId"], "state": "REQUESTED"})
        for item in self.every("/remittance/remittance/reviews", "reviews", "after"):
            if item.get("fromMembershipId") in mine:
                leftovers.append({"kind": "remittance_review", "id": item["remittanceId"], "request_id": item["requestId"], "state": item.get("reviewReason")})
        for item in self.every("/payment/payment/reviews", "reviews", "after"):
            if item.get("requestMembershipId") in mine:
                leftovers.append({"kind": "payment_review", "id": str(item["paymentId"]), "request_id": item["requestId"], "state": item["state"]})
        for item in self.every("/payment/settlement/unpaid-payments", "payments", "after"):
            if item.get("franchiseId") in mine:
                leftovers.append({"kind": "unpaid_payment", "id": str(item["paymentId"]), "request_id": item["requestId"], "state": item["reason"],
                                  "payee": item["franchiseId"], "paid_at": item.get("paidAt")})
        for status_name in PAYOUTS_TO_HANDLE:
            for item in self.payouts(status_name):
                if item.get("merchantId") in mine and item.get("lastAttempt", True) and not item.get("acknowledgedAt"):
                    leftovers.append({"kind": "payout", "id": str(item["payoutId"]), "request_id": payments.get(str(item["paymentId"])), "state": item["payoutStatus"]})
        for op in self.ops:
            if op.request_id not in statuses and op.answer in STORED_STATES:
                leftovers.append({"kind": "missing", "id": op.request_id, "request_id": op.request_id, "state": f"answered {op.answer}, not listed"})
        return statuses, leftovers

    def batch_waits(self):
        path = "/payment/payment/payout-progress/waits"
        first = self.listed(f"{path}?size={PAGE_SIZE}")
        if not isinstance(first, dict) or first.get("paysByBatch") is not True:
            return None
        return {wait["merchantId"]: wait["reason"] for wait in self.every(path, "waits", "after")}

    def settle(self):
        deadline = time.monotonic() + self.config.settle_timeout
        while True:
            statuses, leftovers = self.gather()
            held, leftovers = held_for_a_batch(leftovers, self.batch_waits(), datetime.datetime.now(datetime.timezone.utc), self.zone)
            explained, unexplained = explain(leftovers, self.ops)
            if not unexplained or time.monotonic() >= deadline:
                self.log(f"{len(unexplained)} leftovers unexplained, {len(explained)} explained by an injected fault, {len(held)} paid payments held for a batch")
                return statuses, explained, unexplained, held
            self.log(f"waits for {len(unexplained)} requests in flight")
            time.sleep(SETTLE_POLL_SECONDS)

    def check(self):
        statuses, explained, unexplained, for_a_batch = self.settle()
        merchants = [member for member in self.members.values() if member.kind.startswith("merchant")]
        mismatches = None
        for merchant in merchants:
            status, reply = self.as_staff("POST", f"/payment/settlement/merchant-reconciliation/{merchant.membership_id}/reconcile-again", self.reason("reconciles its merchants after its traffic"))
            if status not in (200, 201, 202, 204):
                self.unexpected(f"reconciling merchant {merchant.membership_id} again", status, reply)
        listed = self.listed("/payment/settlement/merchant-reconciliation")
        if isinstance(listed, dict):
            mismatches = listed.get("mismatches", [])
            ours = [{"kind": "merchant_mismatch", "id": str(item.get("mismatchId")), "merchant": item.get("merchantId"), "state": item.get("equation")} for item in mismatches if item.get("merchantId") in self.members]
            held, _ = explain(ours, self.ops)
            explained += held
            excused = {item["id"] for item in held}
            mismatches = [item for item in mismatches if str(item.get("mismatchId")) not in excused]
        status, ledger = self.internal("/ledger/reconciliation")
        if status != 200 or not isinstance(ledger, dict):
            self.unexpected("GET /ledger/reconciliation", status, ledger)
            ledger = None
        expected, uncertain = expected_balances(self.ops, statuses)
        customers = sorted(member for member in expected if not self.members[member].kind.startswith("merchant"))
        expected = {member: expected[member] for member in customers}
        wallets = {}
        status, reply = self.as_staff("POST", "/money/money/member-money", {"targetMembershipIds": customers})
        if status == 200 and isinstance(reply, list):
            wallets = {wallet["membershipId"]: wallet.get("balance", 0) for wallet in reply}
        else:
            self.unexpected("the wallets", status, reply)
        injected = {}
        for op in self.ops:
            if op.fault:
                injected[op.fault] = injected.get(op.fault, 0) + 1
        report = verdict(ledger, mismatches, wallets, expected, {member: ids for member, ids in uncertain.items() if member in expected}, explained, unexplained, injected, set(self.members), self.answers, self.started_at, for_a_batch)
        report.update(run=self.run_id, config=self.config.__dict__, scenarios=self.counts, requests=len(self.ops), throttled=self.http.throttled, sentAgain=self.sent_again, members=len(self.members), explained=explained)
        return report


def operator_reads(traffic):
    for path in ("/remittance/remittance/reviews?size=200", "/payment/payment/reviews?size=200", "/payment/settlement/unpaid-payments?size=200", "/payment/settlement/payouts?status=NEEDS_REVIEW&size=200", "/payment/settlement/merchant-reconciliation", "/payment/settlement/payout-stop"):
        traffic.listed(path)


def operator_closes_stuck_remittance(traffic):
    mine = set(traffic.members)
    for item in traffic.every("/remittance/remittance/reviews", "reviews", "after"):
        if item.get("fromMembershipId") in mine and item.get("reviewReason") == "BANK_STILL_PROCESSING":
            status, reply = traffic.as_staff("POST", f"/remittance/remittance/reviews/{item['remittanceId']}/close-as-not-paid", traffic.reason("closes a transfer the bank keeps processing"))
            if status not in (200, 409):
                traffic.unexpected("closing a remittance as not paid", status, reply)
            return


def operator_asks_payout_again(traffic):
    mine = set(traffic.members)
    for status_name in ("NEEDS_REVIEW", "PROCESSING", "UNCONFIRMED"):
        for item in traffic.payouts(status_name):
            if item.get("merchantId") in mine and item.get("payoutId") is not None:
                status, reply = traffic.as_staff("POST", f"/payment/settlement/payouts/{item['payoutId']}/ask-again", traffic.reason("asks the bank again about a payout"))
                if status not in (200, 409):
                    traffic.unexpected("asking the bank again about a payout", status, reply)
                return


def act_on_remittance_reviews(reason, action, what):
    def scenario(traffic):
        mine = set(traffic.members)
        for item in traffic.every("/remittance/remittance/reviews", "reviews", "after"):
            if item.get("fromMembershipId") in mine and item.get("reviewReason") == reason:
                status, reply = traffic.as_staff("POST", f"/remittance/remittance/reviews/{item['remittanceId']}/{action}", traffic.reason(what))
                if status not in (200, 409):
                    traffic.unexpected(f"{action} of a remittance", status, reply)
                return

    return scenario


def act_on_payouts(status_name, action, what):
    def scenario(traffic):
        mine = set(traffic.members)
        for item in traffic.payouts(status_name):
            if item.get("merchantId") in mine and item.get("lastAttempt", True) and not item.get("acknowledgedAt"):
                status, reply = traffic.as_staff("POST", f"/payment/settlement/payouts/{item['payoutId']}/{action}", traffic.reason(what))
                if status not in (200, 409):
                    traffic.unexpected(f"{action} of a payout", status, reply)
                return

    return scenario


def operator_acknowledges_payouts(traffic):
    act_on_payouts("PAID_DESPITE_REFUSAL", "acknowledge", "acknowledges a payout the bank refused but paid")(traffic)
    act_on_payouts("CLOSED_BUT_PAID", "acknowledge-closed-but-paid", "claims back a payout the bank paid after it was closed")(traffic)


def send_to_bank_refused_with_code(traffic):
    send_to_bank(traffic.refused_with_a_code(), "send_to_bank_refused_with_code")(traffic)


def merchant_reads(traffic):
    merchant = traffic.merchant("merchant")
    base = f"/payment/merchants/{merchant.membership_id}"
    for path in (base, f"{base}/payments", f"{base}/payments/summary", f"{base}/payouts", f"{base}/reconciliation", f"{base}/changes", f"{base}/api-key-changes"):
        status, reply = traffic.as_member(merchant, "GET", path)
        if status != 200:
            traffic.unexpected(f"GET {path}", status, reply)


def top_up(traffic):
    traffic.top_up(traffic.rng.choice(traffic.pool("customer", traffic.config.customers)), None)


def faulty_top_up(kind, fault):
    return lambda traffic: traffic.top_up(traffic.pool(kind)[0], fault)


def send_to_member(traffic):
    amount = traffic.config.amounts["send"]
    sender = traffic.customer(amount)
    if sender is None:
        return
    funded = [member for member in traffic.pool("customer", traffic.config.customers) if member is not sender and member.funded]
    if funded:
        traffic.remit(sender, amount, None, to_member=traffic.rng.choice(funded))


def send_more_than_held(traffic):
    sender = traffic.customer()
    held = traffic.balance(sender)
    traffic.remit(sender, held + 1, "send_more_than_held", to_bank=traffic.bank_account())


def send_to_bank(suffix, fault):
    def scenario(traffic):
        amount = traffic.config.amounts["send_to_bank"]
        sender = traffic.customer(amount)
        if sender is not None:
            traffic.remit(sender, amount, fault, to_bank=traffic.bank_account(suffix))

    return scenario


def pay(traffic):
    price = traffic.config.amounts["price"]
    payer = traffic.customer(price)
    if payer is not None:
        traffic.pay(payer, traffic.merchant("merchant"), price, None)


def pay_more_than_held(traffic):
    payer = traffic.customer()
    traffic.pay(payer, traffic.merchant("merchant"), traffic.balance(payer) + 1, "pay_more_than_held")


def pay_at(kind, fault):
    def scenario(traffic):
        price = traffic.config.amounts["price"]
        merchant = traffic.switched_off_merchant() if kind == "merchant_switched_off" else traffic.merchant(kind)
        payer = traffic.customer(price)
        if payer is not None:
            traffic.pay(payer, merchant, price, fault)

    return scenario


SCENARIOS = {
    "top_up": Scenario(False, top_up),
    "send_to_member": Scenario(False, send_to_member),
    "send_to_bank": Scenario(False, send_to_bank("", None)),
    "pay": Scenario(False, pay),
    "merchant_reads": Scenario(False, merchant_reads),
    "operator_reads": Scenario(False, operator_reads),
    "operator_closes_stuck_remittance": Scenario(False, operator_closes_stuck_remittance),
    "operator_asks_payout_again": Scenario(False, operator_asks_payout_again),
    "operator_confirms_bank_mismatch": Scenario(False, act_on_remittance_reviews("BANK_ANSWER_MISMATCH", "confirm-bank-mismatch", "confirms a transfer the bank refused but paid")),
    "operator_acknowledges_refunded_but_paid": Scenario(False, act_on_remittance_reviews("REFUNDED_BUT_PAID", "acknowledge-refunded-but-paid", "claims back a transfer the bank paid after the refund")),
    "operator_closes_unanswered_payout": Scenario(False, act_on_payouts("NEEDS_REVIEW", "close-as-not-paid", "closes a payout the bank does not answer")),
    "operator_acknowledges_payouts": Scenario(False, operator_acknowledges_payouts),
    "top_up_bank_refuses": Scenario(True, faulty_top_up("refused", "top_up_bank_refuses")),
    "top_up_bank_no_answer": Scenario(True, faulty_top_up("processing", "top_up_bank_no_answer")),
    "send_more_than_held": Scenario(True, send_more_than_held),
    "send_to_bank_refused": Scenario(True, send_to_bank("-refused", "send_to_bank_refused")),
    "send_to_bank_no_answer": Scenario(True, send_to_bank("-processing", "send_to_bank_no_answer")),
    "send_to_bank_uncancellable": Scenario(True, send_to_bank("-uncancellable", "send_to_bank_uncancellable")),
    "pay_more_than_held": Scenario(True, pay_more_than_held),
    "pay_refused_payout_account": Scenario(True, pay_at("merchant_refused", "pay_refused_payout_account")),
    "pay_unanswered_payout_account": Scenario(True, pay_at("merchant_processing", "pay_unanswered_payout_account")),
    "pay_merchant_without_account": Scenario(True, pay_at("merchant_without_account", "pay_merchant_without_account")),
    "pay_switched_off_merchant": Scenario(True, pay_at("merchant_switched_off", "pay_switched_off_merchant")),
    "send_to_bank_refused_with_code": Scenario(True, send_to_bank_refused_with_code),
    "send_to_bank_refused_but_moved": Scenario(True, send_to_bank(REFUSED_BUT_MOVED, "send_to_bank_refused_but_moved")),
    "send_to_bank_paid_late": Scenario(True, send_to_bank(PAYS_LATE, "send_to_bank_paid_late")),
    "pay_refused_with_code_payout_account": Scenario(True, pay_at("merchant_refused_code", "pay_refused_with_code_payout_account")),
    "pay_refused_but_moved_payout_account": Scenario(True, pay_at("merchant_refused_moved", "pay_refused_but_moved_payout_account")),
    "pay_late_paid_payout_account": Scenario(True, pay_at("merchant_pays_late", "pay_late_paid_payout_account")),
}


def read_env_file(path):
    values = {}
    if path and os.path.exists(path):
        with open(path) as file:
            for line in file:
                name, sep, value = line.rstrip("\n").partition("=")
                if sep and name in STAFF_SETTINGS:
                    values[name] = value
    return values


def arguments(argv):
    parser = argparse.ArgumentParser(description="Drive every flow of JayPay through its gateways, then check the money.")
    parser.add_argument("--config", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "traffic.json"))
    parser.add_argument("--rate", type=float)
    parser.add_argument("--duration", type=float)
    parser.add_argument("--seed", type=int)
    parser.add_argument("--fault-share", dest="fault_share", type=float)
    parser.add_argument("--settle-timeout", dest="settle_timeout", type=float)
    parser.add_argument("--web", default=os.environ.get("TRAFFIC_WEB_URL", "http://localhost:8090"))
    parser.add_argument("--admin", default=os.environ.get("TRAFFIC_ADMIN_URL", "http://localhost:8091"))
    parser.add_argument("--settlement", default=os.environ.get("TRAFFIC_SETTLEMENT_URL", "http://localhost:8097"))
    parser.add_argument("--money-url", default=os.environ.get("TRAFFIC_MONEY_URL"))
    parser.add_argument("--compose-project", default=os.environ.get("TRAFFIC_COMPOSE_PROJECT", compose_probe.default_project()))
    parser.add_argument("--business-zone", default=os.environ.get("TRAFFIC_BUSINESS_ZONE", "Asia/Tokyo"))
    parser.add_argument("--env-file")
    parser.add_argument("--out", default="build/traffic")
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args(argv)
    args.env = read_env_file(args.env_file)
    return args


def main(argv):
    args = arguments(argv)
    if args.list:
        for name, scenario in sorted(SCENARIOS.items()):
            print(f"{'fault' if scenario.fault else 'normal':6}  {name}")
        for name, reason in sorted(PLANNED.items()):
            print(f"{'later':6}  {name}: {reason}")
        return 0
    try:
        with open(args.config) as file:
            config = load_config(json.load(file), {"rate": args.rate, "duration": args.duration, "seed": args.seed, "fault_share": args.fault_share, "settle_timeout": args.settle_timeout})
        traffic = Traffic(config, args)
        traffic.run()
        report = traffic.check()
    except ConfigError as error:
        print(f"traffic: {error}", file=sys.stderr)
        return 2
    os.makedirs(args.out, exist_ok=True)
    stem = os.path.join(args.out, f"traffic-{report['run']}")
    with open(f"{stem}.json", "w") as file:
        json.dump(report, file, indent=2, sort_keys=True)
    text = render(report)
    with open(f"{stem}.txt", "w") as file:
        file.write(text + "\n")
    print(text)
    print(f"traffic: the report is {stem}.json")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
