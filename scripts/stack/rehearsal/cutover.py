import json
import re
import subprocess
import uuid
from collections import namedtuple
from datetime import datetime, timedelta

import compose_probe
from rehearsal.batches import BY_BATCH, STOP, Failed, expect, payout_of
from rehearsal.people import ADMIN, BANK_NOT_LISTED, LISTED_BANK, SETTLEMENT, WEB, Member, Person
from rehearsal.stack import ROOT, settings
from traffic import claim

OLD = f"{ADMIN}/api/payment/payment/old-payouts"
ACCOUNTS = f"{ADMIN}/api/payment/payment/payout-accounts"
TRANSFERS = f"{ADMIN}/api/banking/banking/old-payout-sender/transfers"
CLOSURE = f"{OLD}/closure"
PASSES = f"{ADMIN}/api/payment/payment/ledger-passes"
FINDINGS = f"{ADMIN}/api/payment/payment/ledger-findings"
RECONCILIATION = f"{SETTLEMENT}/api/payment/settlement/merchant-reconciliation"
BANKING = "http://banking-service:8080/banking"
CHECK = "check-payments-against-the-ledger"
DESIGNATE = "designate-first-payout-accounts"
SHOP_EMAIL = "traffic-shop@example.com"
SHOP_ACCOUNT = "TRAFFIC-shop"
SERVICE_USER = "10001:10001"
A_CEILING_WAITS = timedelta(minutes=7)
A_LOCK_IS_WAITED_FOR = 3
PAYOUT_FINDINGS = {"PAYOUT_DIFFERS", "PAYOUT_WITHOUT_AN_ENTRY", "ENTRY_OF_A_PAYOUT_NOT_MADE"}
NOT_SENT = {"NOT_SENT", "REFUSED"}
TAKEN_OVER = ("HANDED_OVER", "RAISED", "SETTLED")
WAITS_FOR_THE_OLD_SENDER = (
    "SELECT payment_id FROM payment WHERE payment_status = 'PAID' AND payout_owed IS NOT NULL "
    "AND NOT EXISTS (SELECT 1 FROM payout_preparation p WHERE p.payment_id = payment.payment_id) ORDER BY payment_id")
NOT_APPROVED = "SELECT payment_id FROM payment WHERE payment_status = 'PAID' AND approved_at IS NULL"
WITHOUT_A_MARK = (
    "SELECT started.payment_id FROM payout_preparation started JOIN payment ON payment.payment_id = started.payment_id "
    "WHERE started.claimed_at IS NULL AND started.batch_source IS NULL AND payment.payment_status = 'PAID'")
OPEN_HANDOVERS = "SELECT payment_id FROM old_payout_handover WHERE handed_over_at IS NULL AND refused_as IS NULL"
WITHOUT_A_ROW = ("SELECT merchant_admission.merchant_id FROM merchant_admission WHERE NOT EXISTS "
                 "(SELECT 1 FROM first_payout_account f WHERE f.merchant_id = merchant_admission.merchant_id)")

Ending = namedtuple("Ending", "status old batches open")

MEANT = {
    "sent": Ending("SETTLED", 1, 0, 0),
    "offset": Ending("SETTLED", 0, 0, 0),
    "recorded": Ending("SETTLED", 0, 1, 0),
    "quoted": Ending("SETTLED", 0, 1, 0),
    "stopped": Ending("SETTLED", 0, 1, 0),
    "voided": Ending("PAID", 0, 0, 1),
    "refused": Ending("PAID", 0, 0, 0),
    "unproved": Ending("PAID", 0, 0, 0),
    "moved": Ending("PAID", 1, 0, 0),
}
LEFT_ON_PURPOSE = ("voided", "refused", "unproved", "moved")


def payment_of(request_id):
    named = re.fullmatch(r"settlement-([0-9]+)(-[0-9]+)?", request_id)
    return named[1] if named else None


def standing(owed, posted, attempts):
    if "PAID" in attempts:
        return "SENT"
    if attempts:
        return "NOT_SENT" if set(attempts) <= NOT_SENT else "UNPROVED"
    if not owed:
        return "NOT_STARTED"
    return "RECORDED" if posted else "QUOTED"


def ending(payment, status, transfers, batches):
    return Ending(status,
                  len([request for request, moved in transfers if moved and payment_of(request) == payment]),
                  len([batch for batch, of, outcome in batches if of == payment and outcome == "MOVED"]),
                  len([batch for batch, of, outcome in batches if of == payment and not outcome]))


def paid_twice(endings):
    return sorted(payment for payment, found in endings.items() if found.old + found.batches > 1)


def not_as_meant(endings, meant):
    return {payment: (wanted, endings.get(payment)) for payment, wanted in meant.items() if endings.get(payment) != wanted}


def left_unmeant(statuses, meant_to_wait):
    return sorted(payment for payment, status in statuses.items() if (status != "SETTLED") != (payment in meant_to_wait))


def what_the_lap_lacks(passes, since):
    if not passes or passes[0]["result"] != "PASS":
        return "the newest pass did not end as PASS"
    ended = {read["lapId"] for read in passes
             if read["lapId"] is not None and read["lapEndedAt"] and datetime.fromisoformat(read["lapStartedAt"]) > since}
    whole = [lap for lap in ended
             if not any(read["notCompared"] or read["lapHeldBy"] or read["phase"] != "ENDED"
                        for read in passes if read["lapId"] == lap)]
    return None if whole else "no lap that began after the last handover has ended with every payment compared"


def seeded(pages):
    return {"fixed": sum(page["fixed"] for page in pages), "refused": sum(sum(page["refused"].values()) for page in pages),
            "skipped": sum(page["skipped"] for page in pages), "notedBefore": sum(page["notedBefore"] for page in pages)}


def woven(steps, before, after):
    missing = (set(before) | set(after)) - {step.__name__ for _, step in steps}
    if missing:
        raise Failed(f"the batches have no step {sorted(missing)} for the cutover to stand at")
    return [each for name, step in steps
            for each in (*before.get(step.__name__, ()), (name, step), *after.get(step.__name__, ()))]


class Held:
    def __init__(self, stack, database, table):
        self.command = stack.compose("exec", "--no-TTY", "postgres", "psql", "--no-psqlrc", "--quiet", "--tuples-only",
                                     "--set", "ON_ERROR_STOP=1", "--username", "jaypay", "--dbname", database)
        self.table = table
        self.session = None

    def __enter__(self):
        self.session = subprocess.Popen(self.command, cwd=ROOT, env=settings(), text=True, stdin=subprocess.PIPE,
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.session.stdin.write(f"BEGIN;\nLOCK TABLE {self.table} IN SHARE MODE;\nSELECT 'held';\n")
        self.session.stdin.flush()
        for line in self.session.stdout:
            if "held" in line:
                return self
        raise Failed(f"the table {self.table} could not be locked")

    def __exit__(self, *_):
        self.session.stdin.close()
        self.session.wait(30)


class Cutover:
    def __init__(self, batches):
        self.batches = batches
        self.stack = batches.stack
        self.people = batches.people
        self.run = batches.run
        self.payer = None
        self.shop = None
        self.at = {}
        self.paid = {}
        self.blocks = {}
        self.old = []
        self.strays = []
        self.answers = {}
        self.refused_at_the_closure = None

    def steps(self):
        return woven(self.batches.steps(), {
            "lift_before_nine": [("read the two checks, the open handovers and the forecast again two banking days later",
                                  self.read_the_checks_again)],
        }, {
            "start": [("pay with the old sender until it leaves every state it can leave", self.make_the_old_states),
                      ("read the preview and the forecast before anything is stopped", self.preview_before_the_stop)],
            "stop_every_payout": [("settle what is under way and read the preview again under the stop", self.settle_under_the_stop)],
            "close_the_old_payouts": [("find the old sender closed at the bank", self.find_the_old_sender_closed)],
            "switch_on_the_accounts": [("hand the payouts of the old sender over", self.hand_the_payouts_over),
                                       ("seed the payout accounts of the merchants admitted before", self.seed_the_payout_accounts),
                                       ("read the two checks after the handovers", self.read_the_checks)],
            "pay_by_batch": [("find each payout of the old sender at its end", self.find_the_old_payouts_at_their_end)],
            "count_the_invariants": [("count the invariants of the cutover", self.count_the_invariants)],
        })

    def rows(self, database, statement):
        return self.stack.sql(database, statement)

    def column(self, database, statement):
        return [row[0] for row in self.rows(database, statement)]

    def reader(self):
        return self.people.staff("ADMIN")

    def stands(self, name):
        payment = self.paid[name]
        owed, posted = self.rows("payment", "SELECT coalesce(payout_owed::text, ''), payout_posted_at IS NOT NULL "
                                            f"FROM payment WHERE payment_id = {payment}")[0]
        return standing(owed, posted == "t", [status for _, status in self.attempts(payment)])

    def attempts(self, payment):
        return self.rows("payment", "SELECT payout.request_id, payout.payout_status FROM payout "
                                    "JOIN payout_payment ON payout_payment.payout_id = payout.payout_id "
                                    f"WHERE payout_payment.payment_id = {payment} ORDER BY payout_payment.attempt")

    def status(self, name):
        return self.column("payment", f"SELECT payment_status FROM payment WHERE payment_id = {self.paid[name]}")[0]

    def until(self, what, found, seconds=120):
        return self.batches.wait(what, found, seconds)

    def pay(self, name, merchant, price):
        self.paid[name] = self.people.pay(self.payer, self.at[merchant], price)

    def stop_merchant(self, merchant):
        _, receipt = self.people.call(self.batches.manager(), "POST", STOP, {
            **self.people.reason("keeps the payouts of one merchant as they are"),
            "commandKey": f"rehearsal-stop-{merchant.id}-{self.run}", "merchantId": merchant.id})
        expect((receipt["outcome"], receipt["scope"], receipt["merchantId"]), ("OPENED", "MERCHANT", merchant.id),
               f"the stop of merchant {merchant.id}")
        self.blocks[merchant.id] = receipt["blockId"]

    def lift_merchant(self, merchant):
        control = self.batches.stopped()["control"]
        _, receipt = self.people.call(self.batches.manager(), "POST", f"{STOP}/lift", {
            **self.people.reason("lets the payouts of one merchant go on"),
            "commandKey": f"rehearsal-lift-{merchant.id}-{self.run}", "merchantId": merchant.id,
            "blockId": self.blocks.pop(merchant.id), "revision": control["revision"], "incarnation": control["incarnation"]})
        expect(receipt["outcome"], "LIFTED", f"the lift of the stop of merchant {merchant.id}")

    def as_payment_service(self, path, body):
        project = self.stack.project
        command = [*compose_probe.container(project), "--user", SERVICE_USER, "--mount",
                   f"type=volume,src={project}_identity-payment-service,dst=/run/proof,"
                   "volume-subpath=service-tokens/banking-service,readonly",
                   compose_probe.CURL_IMAGE, "--noproxy", "*", "-sS", "--max-time", "90", "-w", "\n%{http_code}",
                   "--variable", "proof@/run/proof", "--expand-header", "X-JayPay-Service-Token: {{proof}}",
                   "-H", "X-JayPay-Service: payment-service", "--url", f"{BANKING}{path}", "--config", "-"]
        sent = json.dumps(body).replace("\\", "\\\\").replace('"', '\\"')
        out = self.stack.run(command, f'request = "POST"\nheader = "Content-Type: application/json"\ndata-binary = "{sent}"\n')
        answer, _, status = out.rpartition("\n")
        return int(status), json.loads(answer or "null")

    def shop_of_the_traffic(self):
        paid = self.until("a payment of the traffic generator that the old sender paid",
                          lambda: self.column("payment", "SELECT DISTINCT franchise_id FROM payment WHERE payment_status = 'SETTLED'"), 300)
        person = Person("customer", "jaypay-customer-site", SHOP_EMAIL, self.stack.setting("SEED_CUSTOMER_PASSWORD"))
        shop = Member(person, claim(person.token(), "membership_id"), SHOP_ACCOUNT, BANK_NOT_LISTED)
        expect(paid, [shop.id], "the merchants the old sender paid before the rehearsal paid anything")
        expect(self.column("payment", "SELECT merchant_id FROM merchant_admission"), [shop.id],
               "the merchants admitted before the rehearsal admitted one")
        return shop

    def refund(self, payment, amount, paid):
        _, refund = self.people.call(self.batches.operator(), "POST", f"{ADMIN}/api/payment/payments/{payment}/refunds", {
            "amount": amount, "expectedRefundableAmount": paid, "memo": f"rehearsal {self.run}",
            "reason": "REQUESTED_BY_CUSTOMER", "reference": f"rehearsal-{self.run}"}, expect=(200, 201),
            key=f"rehearsal-{self.run}-refund-of-the-old-sender")
        expect((refund["refundStatus"], refund["afterPayout"], refund["merchantShare"]), ("SUCCEEDED", True, payout_of(amount)),
               "a refund after a payout of the old sender")

    def make_the_old_states(self):
        self.shop = self.shop_of_the_traffic()
        self.payer = self.people.join("customer")
        self.people.top_up(self.payer, 2_000_000)
        self.at = {"plain": self.people.merchant(), "recorded": self.people.merchant(), "quoted": self.people.merchant(),
                   "processing": self.people.merchant(ending="-processing"), "refusing": self.people.merchant(ending="-refused")}
        self.pay("sent", "plain", 300_000)
        self.pay("voided", "processing", 40_000)
        self.pay("unproved", "processing", 60_000)
        self.pay("refused", "refusing", 70_000)
        self.until("the old sender to pay a merchant", lambda: self.status("sent") == "SETTLED")
        self.refund(self.paid["sent"], 50_000, 300_000)
        self.pay("offset", "plain", 50_000)
        self.until("the old sender to settle a payment that an offset takes whole", lambda: self.status("offset") == "SETTLED")
        self.stop_merchant(self.shop)
        with Held(self.stack, "payment", "payout_payment"):
            self.pay("recorded", "recorded", 110_000)
            self.until("the ledger to record a payout that gets no attempt", lambda: self.stands("recorded") == "RECORDED")
            self.stop_merchant(self.at["recorded"])
            self.stack.sleep(A_LOCK_IS_WAITED_FOR)
        with Held(self.stack, "money", "payout_obligation"):
            self.pay("quoted", "quoted", 80_000)
            self.pay("moved", "quoted", 90_000)
            self.until("the old sender to quote two payouts the ledger does not record",
                       lambda: (self.stands("quoted"), self.stands("moved")) == ("QUOTED", "QUOTED"))
            self.stop_merchant(self.at["quoted"])
            self.stack.sleep(A_LOCK_IS_WAITED_FOR)
        self.lift_merchant(self.shop)
        self.until("the bank to refuse one payout and to keep two",
                   lambda: [self.stands(name) for name in ("voided", "unproved", "refused")] == ["UNPROVED", "UNPROVED", "NOT_SENT"])
        expect({name: self.stands(name) for name in self.paid},
               {"sent": "SENT", "offset": "RECORDED", "recorded": "RECORDED", "quoted": "QUOTED", "moved": "QUOTED",
                "voided": "UNPROVED", "unproved": "UNPROVED", "refused": "NOT_SENT"}, "where each payout of the old sender stands")
        expect(self.rows("payment", f"SELECT payout_owed, payout_offset FROM payment WHERE payment_id = {self.paid['offset']}"),
               [[str(payout_of(50_000)), str(payout_of(50_000))]], "the payout an offset took whole")
        expect(self.batches.transfers_to(self.at["plain"].account), [[f"settlement-{self.paid['sent']}", str(payout_of(300_000))]],
               "the transfers of the old sender to the merchant it paid")
        expect(self.column("banking", f"SELECT status FROM bank_transfer WHERE request_id = 'settlement-{self.paid['refused']}'"),
               ["FAILED"], "the payout the bank refused")

    def pages(self, url, rows):
        after, found = None, []
        while True:
            _, page = self.people.call(self.reader(), "GET", url + (("&" if "?" in url else "?") + f"after={after}" if after else ""))
            found += page[rows]
            after = page["nextAfter"]
            if after is None:
                return found

    def preview(self):
        merchants = {merchant["merchantId"]: merchant for merchant in self.pages(f"{OLD}/preview", "merchants")}
        return {name: (merchants[merchant.id]["stopsTheCutover"],
                       {verdict: (counted["payments"], counted["amount"]) for verdict, counted in merchants[merchant.id]["payments"].items()})
                for name, merchant in self.at.items() if merchant.id in merchants}

    def forecast(self):
        merchants = self.pages(f"{OLD}/forecast?days=7", "merchants")
        expect([merchant["merchantId"] for merchant in merchants if merchant["overABatch"]], [],
               "the merchants with more payments than one batch takes after seven days of the stop")
        return {merchant["merchantId"]: merchant["waiting"]["payments"] for merchant in merchants}

    def preview_before_the_stop(self):
        _, refused = self.people.call(self.batches.operator(), "GET", f"{OLD}/preview", expect=(403,))
        expect(refused.get("error"), "FORBIDDEN", "the preview for a staff member without the role admin")
        expect(self.preview(), {
            "processing": (True, {"ATTEMPT_NOT_PROVED": (2, payout_of(40_000) + payout_of(60_000))}),
            "refusing": (False, {"TO_HAND_OVER": (1, payout_of(70_000))}),
            "quoted": (False, {"TO_ASK_THE_LEDGER": (2, payout_of(80_000) + payout_of(90_000))}),
            "recorded": (False, {"TO_ASK_THE_LEDGER": (1, payout_of(110_000))}),
        }, "the preview before the stop")
        waiting = self.forecast()
        expect([waiting.get(self.at[name].id) for name in ("plain", "processing", "refusing", "quoted", "recorded")], [0, 2, 1, 2, 1],
               "the payments the forecast counts as waiting for each merchant")

    def settle_under_the_stop(self):
        for name in ("recorded", "quoted"):
            self.lift_merchant(self.at[name])
        expect(self.batches.stopped()["stopped"], True, "the stop of every payout after the stops of one merchant were lifted")
        self.pay("stopped", "plain", 25_000)
        moved = {"requestId": f"settlement-{self.paid['moved']}", "toBankName": self.at["quoted"].bank,
                 "toBankAccountNumber": self.at["quoted"].account, "moneyAmount": payout_of(90_000)}
        status, sent = self.as_payment_service("/firmbanking/request", moved)
        expect((status, sent.get("transferStatus"), sent.get("moneyMoved")), (200, "SUCCEEDED", True),
               "a transfer of the old sender that payment-service does not know")
        for request, state in self.attempts(self.paid["voided"]):
            if state not in NOT_SENT:
                status, voided = self.as_payment_service("/firmbanking/void", {
                    "requestId": request, **self.people.reason("voids a payout the bank keeps processing"), "staff": f"rehearsal-{self.run}"})
                expect((status, voided.get("outcome")), (200, "VOIDED"), f"the void of {request}")
        self.until("the old sender to read the void of the bank", lambda: self.stands("voided") == "NOT_SENT")
        expect({name: self.stands(name) for name in ("stopped", "unproved", "recorded", "quoted", "moved")},
               {"stopped": "NOT_STARTED", "unproved": "UNPROVED", "recorded": "RECORDED", "quoted": "QUOTED", "moved": "QUOTED"},
               "the payouts a run of the old sender leaves as they are under the stop")
        expect(self.preview(), {
            "processing": (True, {"ATTEMPT_NOT_PROVED": (1, payout_of(60_000)), "TO_HAND_OVER": (1, payout_of(40_000))}),
            "refusing": (False, {"TO_HAND_OVER": (1, payout_of(70_000))}),
            "quoted": (False, {"TO_ASK_THE_LEDGER": (2, payout_of(80_000) + payout_of(90_000))}),
            "recorded": (False, {"TO_ASK_THE_LEDGER": (1, payout_of(110_000))}),
        }, "the preview under the stop")
        self.forecast()
        self.old = self.column("payment", WAITS_FOR_THE_OLD_SENDER)
        ours = [self.paid[name] for name in ("recorded", "quoted", "moved", "voided", "unproved", "refused")]
        self.strays = sorted(set(self.old) - set(ours), key=int)
        expect(sorted(set(ours) - set(self.old)), [], "the payouts of the old sender that the first query of Before the switch misses")
        expect(self.column("payment", "SELECT DISTINCT franchise_id FROM payment "
                                      f"WHERE payment_id IN ({', '.join(self.strays) or 'NULL'})"),
               [self.shop.id] if self.strays else [], "the merchants of the payouts the stop caught under way")
        expect(self.column("payment", NOT_APPROVED), [], "the paid payments without the day they were approved on")
        expect(self.column("payment", WITHOUT_A_MARK), [], "the payments without the mark of the batches")

    def closure(self):
        return self.people.call(self.batches.closer, "GET", CLOSURE)[1]

    def find_the_old_sender_closed(self):
        late = {"requestId": f"settlement-{self.paid['stopped']}", "toBankName": self.at["plain"].bank,
                "toBankAccountNumber": self.at["plain"].account, "moneyAmount": payout_of(25_000)}
        status, refused = self.as_payment_service("/firmbanking/request", late)
        expect((status, refused.get("error")), (403, "OLD_PAYOUT_SENDER_CLOSED"), "a payout of the old sender after the closure")
        closure = self.closure()
        expect((closure["closed"], closure["remaining"], closure["banking"]["refused"]), (True, [], 1),
               "the closure after one payout of the old sender was turned away")
        expect(self.column("banking", "SELECT last_refused_request_id FROM old_payout_sender_closure"), [late["requestId"]],
               "the request the closure of the bank names as turned away")
        expect(self.rows("banking", f"SELECT 1 FROM bank_transfer WHERE request_id = '{late['requestId']}'"), [],
               "the row of a payout that was turned away")
        self.refused_at_the_closure = (closure["ledger"]["refused"], closure["banking"]["refused"])

    def hand_over(self, payment, run=None, person=None, expect_status=(200, 409)):
        return self.people.call(person or self.batches.closer, "POST", f"{OLD}/{payment}/handover",
                                {"runId": run or self.batches.cutover_run, **self.people.reason("hands a payout of the old sender over")},
                                expect=expect_status)

    def proved(self, requests):
        _, read = self.people.call(self.reader(), "GET", TRANSFERS + "?" + "&".join(f"requestId={request}" for request in requests))
        expect(read["closed"], True, "the closure as the transfers are read")
        return {transfer["requestId"]: transfer["proved"] for transfer in read["transfers"]}

    def hand_the_payouts_over(self):
        named = {name: [request for request, _ in self.attempts(self.paid[name])] or [f"settlement-{self.paid[name]}"]
                 for name in ("recorded", "quoted", "moved", "voided", "unproved", "refused")}
        proved = self.proved([request for requests in named.values() for request in requests])
        expect({name: sorted({proved[request] for request in requests}) for name, requests in named.items()},
               {"recorded": ["NOT_SENT"], "quoted": ["NOT_SENT"], "moved": ["MOVED"], "voided": ["NOT_SENT"],
                "unproved": ["NOTHING"], "refused": ["NOT_SENT"]}, "what the transfers of the old sender prove")
        refusal = lambda verdict: (409, "OLD_PAYOUT_NOT_TO_HAND_OVER", verdict)
        wanted = {"voided": (200, "HANDED_OVER", None), "refused": (200, "HANDED_OVER", None), "recorded": (200, "HANDED_OVER", None),
                  "quoted": (200, "RAISED", None), "moved": (200, "REFUSED", "OLD_TRANSFER_MOVED"),
                  "unproved": refusal("ATTEMPT_NOT_PROVED"), "sent": refusal("NOT_A_PAYOUT_OF_THE_OLD_SENDER"),
                  "offset": refusal("NOT_A_PAYOUT_OF_THE_OLD_SENDER"), "stopped": refusal("NOT_A_PAYOUT_OF_THE_OLD_SENDER")}
        brief = lambda status, answer: (status, answer.get("decision") or answer.get("error"), answer.get("reason") or answer.get("verdict"))
        self.answers = {payment: self.hand_over(payment) for payment in sorted({*self.old, *self.paid.values()}, key=int)}
        expect({name: brief(*self.answers[self.paid[name]]) for name in wanted}, wanted, "the answers to the handovers")
        for payment in self.strays:
            if self.answers[payment][1].get("decision") not in TAKEN_OVER:
                raise Failed(f"the payout of payment {payment}, which the stop caught under way, was not taken over: {self.answers[payment]}")
        expect({payment: self.hand_over(payment) for payment in self.answers}, self.answers, "the answers to the same handovers sent again")
        status, another = self.hand_over(self.paid["voided"], run=str(uuid.uuid4()))
        expect((status, another.get("error"), another.get("runId")), (409, "OLD_PAYOUT_HANDOVER_OF_ANOTHER_RUN", self.batches.cutover_run),
               "a handover that another run asks for")
        _, refused = self.hand_over(self.paid["refused"], person=self.reader(), expect_status=(403,))
        expect(refused.get("error"), "FORBIDDEN", "a handover by an admin without settlement-admin")
        expect(self.column("payment", OPEN_HANDOVERS), [], "the handovers that are open")
        expect(self.rows("payment", "SELECT payment_id, refused_as FROM old_payout_handover WHERE refused_as IS NOT NULL"),
               [[self.paid["moved"], "OLD_TRANSFER_MOVED"]], "the handovers that were refused")
        handed = sorted((payment for payment, (_, answer) in self.answers.items() if answer.get("decision") == "HANDED_OVER"), key=int)
        for table in ("payout_handover", "payout_batch_input"):
            expect(sorted(self.column("money", f"SELECT payment_id FROM {table}"), key=int), handed, f"the rows of {table} at the ledger")
        expect(self.preview(), {"processing": (True, {"ATTEMPT_NOT_PROVED": (1, payout_of(60_000))}),
                                "quoted": (False, {"TO_ASK_THE_LEDGER": (1, payout_of(90_000))})},
               "the preview after the handovers, which still counts the refused one")

    def seed(self):
        pages, after = [], None
        while True:
            _, page = self.people.call(self.batches.closer, "POST", f"{ACCOUNTS}/seed?size=2" + (f"&after={after}" if after else ""),
                                       {"runId": self.batches.cutover_run, **self.people.reason("seeds the payout accounts")})
            pages.append(page)
            after = page["nextAfter"]
            if after is None:
                return seeded(pages)

    def first_accounts(self):
        return {merchant: (outcome, answer) for merchant, outcome, answer in self.rows(
            "payment", "SELECT merchant_id, coalesce(outcome, ''), coalesce(last_answer, '') FROM first_payout_account")}

    def seed_the_payout_accounts(self):
        ours = [merchant.id for merchant in self.at.values()]
        outcomes = {merchant["merchantId"]: merchant["outcome"] for merchant in self.pages(f"{ACCOUNTS}/preview", "merchants")}
        expect(outcomes, {self.shop.id: "BANK_NAME_NOT_LISTED", **{merchant: "READY" for merchant in ours}},
               "the preview of the payout accounts")
        expect(sorted(self.first_accounts()), [self.shop.id], "the merchants the first page sent to each instance fixed")
        expect(self.seed(), {"fixed": len(ours), "refused": 0, "skipped": 0, "notedBefore": 1}, "the first run of the seed")
        expect(self.seed(), {"fixed": 0, "refused": 0, "skipped": 0, "notedBefore": len(ours) + 1}, "the second run of the seed")
        expect(self.column("payment", WITHOUT_A_ROW), [], "the admitted merchants without a row of the first payout account")

        def designated():
            self.batches.job("payment", DESIGNATE)
            return self.first_accounts() == {self.shop.id: ("REFUSED", "BANK_NAME_NOT_LISTED"),
                                             **{merchant: ("DESIGNATED", "") for merchant in ours}}
        self.until("the payout accounts of the seed", designated)
        expect(self.batches.merchant_read(self.shop)["payoutAccount"], {"state": "REFUSED", "reason": "BANK_NAME_NOT_LISTED"},
               "what the merchant the seed refused reads")
        eligible = {self.batches.payout_account(merchant)[1]["eligibleAt"] for merchant in self.at.values()}
        expect(len(eligible), 1, "the days the seeded payout accounts are eligible from")
        own = {"bankCode": LISTED_BANK[1], "bankAccountNumber": f"{SHOP_ACCOUNT}-1"}
        self.people.call(self.shop.person, "PUT", f"{WEB}/api/payment/merchants/{self.shop.id}/payout-account", own)
        self.shop.account = own["bankAccountNumber"]

        def named():
            self.batches.job("payment", DESIGNATE)
            status, account = self.batches.payout_account(self.shop, expect_status=(200, 404))
            return account if status == 200 else None
        account = self.until("the payout account the refused merchant named itself", named)
        expect((account["source"], account["eligibleAt"]), ("MERCHANT", eligible.pop()), "the payout account the refused merchant named")
        expect(self.batches.stopped()["stopped"], True, "the stop after the seed")

    def read_the_checks(self, moves=True):
        expect(self.column("payment", OPEN_HANDOVERS), [], "the handovers that are open before the checks")
        since = datetime.fromisoformat(self.column("payment", "SELECT max(handed_over_at) FROM old_payout_handover")[0])

        def judged():
            self.batches.job("payment", CHECK)
            lacks = what_the_lap_lacks(self.people.call(self.batches.operator(), "GET", PASSES)[1]["passes"], since)
            if lacks and moves:
                self.batches.move(self.batches.now() + A_CEILING_WAITS, reconciled=False)
            return lacks is None
        self.batches.wait("a lap of the check of the payments that began after the last handover and ended", judged, 600, 0)
        for state in ("", "?state=accepted"):
            _, read = self.people.call(self.batches.operator(), "GET", FINDINGS + state)
            expect([finding for finding in read["findings"] if finding.get("kind") in PAYOUT_FINDINGS], [],
                   f"the findings about a payout {state}")
        expect(self.people.call(self.batches.operator(), "GET", f"{FINDINGS}?state=not-compared")[1]["findings"], [],
               "the payments the check could not compare")
        for merchant in (self.shop, *self.at.values()):
            _, again = self.people.call(self.batches.manager(), "POST", f"{RECONCILIATION}/{merchant.id}/reconcile-again",
                                        self.people.reason("reconciles the merchant after the handovers"))
            expect((again["status"], again["mismatches"]), ("RECONCILED", []), f"the reconciliation of merchant {merchant.id}")
        _, read = self.people.call(self.batches.manager(), "GET", RECONCILIATION)
        expect((read["mismatches"], datetime.fromisoformat(read["checkedAt"]) > since), ([], True),
               "the reconciliation of the merchants after the last handover")

    def read_the_checks_again(self):
        self.read_the_checks(moves=False)
        self.forecast()
        expect(self.batches.stopped()["stopped"], True, "the stop while the checks are read again")

    def batch_rows(self):
        return self.rows("payment", "SELECT batch.batch_id, of.payment_id, coalesce(batch.outcome, '') FROM payout_batch AS batch "
                                    "JOIN payout_batch_payment AS of USING (batch_id)")

    def moved_transfers(self):
        return [(request, moved == "t") for request, moved in
                self.rows("banking", "SELECT request_id, money_moved FROM pretend_bank_received_transfer")]

    def endings(self, payments):
        transfers, batches = self.moved_transfers(), self.batch_rows()
        statuses = dict(self.rows("payment", "SELECT payment_id, payment_status FROM payment"))
        return {payment: ending(payment, statuses[payment], transfers, batches) for payment in payments}

    def batches_with(self, name):
        return sorted({(batch, outcome) for batch, payment, outcome in self.batch_rows() if payment == self.paid[name]})

    def find_the_old_payouts_at_their_end(self):
        taken = ("recorded", "quoted", "stopped")

        def settled():
            self.batches.job("payment", BY_BATCH)
            return ({self.status(name) for name in taken} == {"SETTLED"}
                    and [batch[2] for batch in self.batches.batches_of(self.shop)[:1]] == ["MOVED"]
                    and [outcome for _, outcome in self.batches_with("refused")] == ["REFUSED"])
        self.until("the batches to pay what the cutover took over", settled, 300)
        for name, merchant, price in (("recorded", "recorded", 110_000), ("quoted", "quoted", 80_000), ("stopped", "plain", 25_000)):
            (batch, outcome), = self.batches_with(name)
            expect(outcome, "MOVED", f"the batch of the payment {name}")
            self.batches.paid_by(batch, payout_of(price), self.at[merchant].account, [self.paid[name]])
        expect(self.batches.transfers_to(self.at["plain"].account)[0], [f"settlement-{self.paid['sent']}", str(payout_of(300_000))],
               "the transfer of the old sender to the merchant it paid")
        expect(len(self.batches.transfers_to(self.at["plain"].account)), 2, "the transfers to the merchant the old sender paid")
        expect([row[0].split("-")[0] for row in self.batches.transfers_to(self.at["quoted"].account)], ["settlement", "payout"],
               "the transfers to the merchant whose old transfer payment-service does not know")
        (open_batch, outcome), = self.batches_with("voided")
        expect(outcome, "", "the batch to an account the bank does not answer for")
        expect(self.rows("banking", "SELECT bank_decision, money_moved FROM pretend_bank_received_transfer "
                                    f"WHERE request_id = 'payout-batch-{open_batch}'"), [["ACCEPTED", "f"]],
               "the transfer the bank keeps processing")
        expect(self.rows("banking", "SELECT DISTINCT answer FROM payout_batch_bank_evidence "
                                    f"WHERE batch_id = '{open_batch}' AND answer NOT IN ('NO_ANSWER', 'STILL_PROCESSING')"), [],
               "the answers of the bank that would end the open batch")
        shop_batch, amount, _ = self.batches.batches_of(self.shop)[0]
        expect(self.rows("banking", "SELECT amount, money_moved FROM pretend_bank_received_transfer "
                                    f"WHERE request_id = 'payout-batch-{shop_batch}' AND to_account = '{self.shop.account}'"),
               [[amount, "t"]], "the transfer to the account the merchant of the traffic named itself")
        expect({name: self.batches_with(name) for name in ("sent", "offset", "unproved", "moved")},
               {"sent": [], "offset": [], "unproved": [], "moved": []}, "the batches of the payments no batch may take")
        expect(self.column("money", f"SELECT count(*) FROM payout_obligation WHERE payment_id = {self.paid['quoted']}"), ["1"],
               "the payouts the ledger recorded for the payment that was raised")

    def count_the_invariants(self):
        counted = {}
        everything = self.endings(self.column("payment", "SELECT payment_id FROM payment"))
        counted["payments whose money left more than once, by the old sender and the batches together"] = len(paid_twice(everything))
        named = {self.paid[name]: wanted for name, wanted in MEANT.items()}
        counted["payouts of the old sender that did not end as meant"] = len(not_as_meant(everything, named))
        meant_to_wait = {self.paid[name] for name in LEFT_ON_PURPOSE}
        of_the_old_sender = {payment: everything[payment].status for payment in {*self.old, *named}}
        counted["payouts of the old sender that wait without being meant to, or were paid though they had to wait"] = len(
            left_unmeant(of_the_old_sender, meant_to_wait))
        handed = [payment for payment, (_, answer) in self.answers.items() if answer.get("decision") == "HANDED_OVER"]
        for table in ("payout_obligation", "payout_batch_input", "payout_handover"):
            rows = self.column("money", f"SELECT payment_id FROM {table} WHERE payment_id IN ({', '.join(handed)})")
            counted[f"payouts that were handed over without exactly one row of {table}"] = len(
                [payment for payment in handed if rows.count(payment) != 1])
        counted["handovers that are open"] = len(self.column("payment", OPEN_HANDOVERS))
        closure = self.closure()
        counted["requests the two closures turned away since the rehearsal tried one"] = (
            closure["ledger"]["refused"] + closure["banking"]["refused"] - sum(self.refused_at_the_closure))
        expect(self.preview(), {"processing": (True, {"ATTEMPT_NOT_PROVED": (1, payout_of(60_000))}),
                                "quoted": (False, {"TO_ASK_THE_LEDGER": (1, payout_of(90_000))})},
               "the payouts the preview still shows as stopped at the end")
        expect(self.column("banking", f"SELECT status FROM bank_transfer WHERE request_id = 'settlement-{self.paid['unproved']}'"),
               ["PENDING"],
               "the transfer the bank never answered for")
        for merchant in (self.shop, *self.at.values()):
            _, again = self.people.call(self.batches.manager(), "POST", f"{RECONCILIATION}/{merchant.id}/reconcile-again",
                                        self.people.reason("reconciles the merchant at the end"))
            expect((again["status"], again["mismatches"]), ("RECONCILED", []), f"the reconciliation of merchant {merchant.id}")
        for what, found in counted.items():
            print(f"rehearsal:        {found} {what}")
        broken = {what: found for what, found in counted.items() if found}
        if broken:
            detail = {"twice": paid_twice(everything), "not as meant": not_as_meant(everything, named),
                      "left": left_unmeant(of_the_old_sender, meant_to_wait)}
            raise Failed(f"the invariants of the cutover do not hold: {broken}: {detail}")
