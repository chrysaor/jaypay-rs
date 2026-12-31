import secrets
import time
import uuid
from datetime import datetime, timedelta, timezone
from zoneinfo import ZoneInfo

from rehearsal import clock, limits
from rehearsal.people import ADMIN, BANK_NOT_LISTED, LISTED_BANK, SETTLEMENT, WEB, People, Unexpected

CLOSURE = f"{ADMIN}/api/payment/payment/old-payouts/closure"
STOP = f"{SETTLEMENT}/api/payment/settlement/payout-stop"
BY_BATCH = "pay-merchants-by-batch"
SATURDAY = 5
FEE_BASIS_POINTS = 300
RECONCILIATIONS_THAT_DID_NOT_PASS = (
    "SELECT count(*) FROM ledger_reconciliation_run WHERE outcome <> 'RUNNING' "
    "AND (outcome <> 'COMPLETED' OR result NOT IN ('PASS', 'NOT_APPLICABLE'))")
ROUNDS_DECIDED = ("SELECT count(DISTINCT instance) FROM ledger_reconciliation_run WHERE reason = 'SCHEDULED' AND result = 'PASS' "
                  "AND payout_round_id IS NOT NULL AND ended_at > '{lifted}'")
LAST_RECONCILIATION = "SELECT result FROM ledger_reconciliation_run WHERE outcome <> 'RUNNING' ORDER BY started_at DESC LIMIT 1"
SETTLEMENT_STEPS = ["SETTLEMENT_STARTED", "MERCHANT_PAID_OUT", "PAYMENT_SETTLED"]


class Failed(SystemExit):
    def __init__(self, what):
        super().__init__(f"rehearsal: FAILED: {what}")


def expect(found, expected, what):
    if found != expected:
        raise Failed(f"{what}: expected {expected!r}, found {found!r}")


def payout_of(price):
    return price - price * FEE_BASIS_POINTS // 10_000


class Batches:
    def __init__(self, stack):
        self.stack = stack
        self.run = secrets.token_hex(4)
        self.people = People(stack, self.run)
        self.zone = None
        self.closer = None
        self.cutover_run = str(uuid.uuid4())
        self.old_transfers = None
        self.payer = None
        self.plain = None
        self.large = None
        self.late = None
        self.eligible_at = None
        self.late_eligible_at = None
        self.large_account = None
        self.late_account = None
        self.lifted_after = None
        self.payments = {}
        self.moved_at = []

    def steps(self):
        return [
            ("start the stack with two instances of payment, money and banking", self.start),
            ("stop every payout", self.stop_every_payout),
            ("close the old payouts through the admin console", self.close_the_old_payouts),
            ("install the clock and switch on the grants, the payout accounts and the designation", self.switch_on_the_accounts),
            ("admit the merchants after the closure and read their payout accounts", self.admit_the_merchants),
            ("pay the merchants and move to the day before the first payout", self.pay_and_wait_a_day),
            ("move to the morning of the payout and switch on the batches under the stop", self.switch_on_the_batches),
            ("approve the limits with two logins under the stop", self.approve_the_limits),
            ("lift the stop before 09:00 and find no batch", self.lift_before_nine),
            ("pay the eligible merchants by batch after 09:00", self.pay_by_batch),
            ("settle a payment that an offset takes whole without the bank", self.settle_without_a_transfer),
            ("find no new batch on a Saturday", self.find_no_batch_on_a_saturday),
            ("count the invariants", self.count_the_invariants),
        ]

    def wait(self, what, found, seconds=120, every=2):
        deadline = time.monotonic() + seconds
        while True:
            answer = found()
            if answer:
                return answer
            if time.monotonic() >= deadline:
                raise Failed(f"{what} did not happen in {seconds} seconds")
            self.stack.sleep(every)

    def now(self):
        return clock.shown(self.stack)[1]

    def operator(self):
        return self.people.staff("OPERATOR")

    def manager(self):
        return self.people.staff("SETTLEMENT_MANAGER", "jaypay-settlement-site")

    def start(self):
        self.stack.secrets()
        self.stack.up()
        for service in ("payment-service", "money-service", "banking-service"):
            self.stack.instances(service)
        self.zone = ZoneInfo(self.stack.business_zone())

    def stopped(self):
        return self.people.call(self.manager(), "GET", STOP)[1]

    def stop(self):
        self.people.call(self.manager(), "POST", STOP,
                         {**self.people.reason("stops every payout for the cutover"), "commandKey": f"rehearsal-stop-{self.run}"})
        read = self.stopped()
        expect((read["stopped"], read["cause"], read["newPayoutsStart"]), (True, "STAFF", False), "the stop of every payout")

    def lift(self):
        read = self.stopped()
        control = read["control"]
        self.people.call(self.manager(), "POST", f"{STOP}/lift", {
            **self.people.reason("lifts the stop after the cutover"), "commandKey": f"rehearsal-lift-{self.run}",
            "blockId": read["blockId"], "revision": control["revision"], "incarnation": control["incarnation"]})

    def payouts_start(self):
        return self.stopped()["newPayoutsStart"]

    def closure(self):
        return {"runId": self.cutover_run, "irreversible": True, **self.people.reason("closes the old payouts")}

    def stop_every_payout(self):
        self.closer = self.people.staff_with("admin", "settlement-admin")
        _, answer = self.people.call(self.closer, "POST", CLOSURE, self.closure(), expect=(409,))
        expect(answer.get("error"), "OLD_PAYOUT_CLOSURE_NEEDS_THE_STOP", "a closure without the stop")
        self.stop()

    def close_the_old_payouts(self):
        body = self.closure()
        _, answer = self.people.call(self.people.staff("ADMIN"), "POST", CLOSURE, body, expect=(403,))
        expect(answer.get("error"), "FORBIDDEN", "what the gateway answers an admin without settlement-admin")
        expect(self.closed_sides(), (0, 0), "the sides that are closed before the closure")
        for _ in range(5):
            _, answer = self.people.call(self.closer, "POST", CLOSURE, body)
            if answer["decision"] == "CLOSED":
                break
        expect(answer["decision"], "CLOSED", "the closure of the old payouts")
        expect((answer["ledger"]["staff"], answer["banking"]["staff"]), (self.closer.name, self.closer.name),
               "the staff member the two closures name")
        _, read = self.people.call(self.closer, "GET", CLOSURE)
        expect(read["closed"], True, "the closure as it is read")
        expect(self.closed_sides(), (1, 1), "the rows of the two closures")
        self.old_transfers = self.transfers_of_the_old_sender()

    def transfers_of_the_old_sender(self):
        return self.stack.number(
            "banking", "SELECT (SELECT count(*) FROM pretend_bank_received_transfer WHERE request_id LIKE 'settlement-%') "
                       "+ (SELECT count(*) FROM bank_transfer WHERE request_id LIKE 'settlement-%')")

    def closed_sides(self):
        return (self.stack.number("money", "SELECT count(*) FROM single_payout_grant_closure"),
                self.stack.number("banking", "SELECT count(*) FROM old_payout_sender_closure"))

    def every_instance(self, service, what, holds):
        for instance in self.stack.instances(service):
            status, answer = holds(instance)
            if status is not None:
                raise Failed(f"{instance} {what}: {status} {answer}")

    def grants_answer(self, on):
        def asked(instance):
            status, answer = self.stack.ask("http://money-service:8080/ledger/payout-batches/recorded/1?merchantId=1", instance)
            return (None, None) if (status != 404) == on and status < 500 else (status, answer)
        return asked

    def accounts_answer(self, on):
        def asked(instance):
            status, answer = self.stack.ask("http://banking-service:8080/banking/payout-accounts/1", instance)
            routed = not (status == 404 and isinstance(answer, dict) and answer.get("error") == "Not Found")
            return (None, None) if routed == on and status < 500 else (status, answer)
        return asked

    def seed_answers(self, on):
        def asked(instance):
            status, answer = self.stack.ask(
                "http://payment-service:8080/payment/payout-accounts/seed?size=1", instance, "POST",
                ("X-JayPay-Staff: rehearsal-check", "X-JayPay-Staff-Roles: settlement-admin"),
                {"runId": str(uuid.uuid4()), **self.people.reason("reads the first page of the seed")})
            off = status == 409 and answer.get("error") == "PAYOUT_ACCOUNT_SEED_SWITCHED_OFF"
            return (None, None) if (status == 200 and on) or (off and not on) else (status, answer)
        return asked

    def pays_by_batch(self, on):
        def asked(instance):
            status, answer = self.stack.ask(f"http://payment-service:8080/payment/jobs/{BY_BATCH}", instance,
                                            headers=("X-JayPay-Staff: rehearsal-check",))
            return (None, None) if status == 200 and answer.get("switchedOn") is on else (status, answer)
        return asked

    def switch_on_the_accounts(self):
        self.every_instance("money-service", "has the grants before the switch", self.grants_answer(False))
        self.every_instance("banking-service", "has the payout accounts before the switch", self.accounts_answer(False))
        self.every_instance("payment-service", "seeds before the switch", self.seed_answers(False))
        clock.install(self.stack)
        self.stack.switch_on("money-service", "MONEY_PAYOUT_DISPATCH_GRANTS")
        self.every_instance("money-service", "does not have the grants", self.grants_answer(True))
        self.stack.switch_on("banking-service", "BANKING_PAYOUT_ACCOUNTS")
        self.every_instance("banking-service", "does not have the payout accounts", self.accounts_answer(True))
        self.stack.switch_on("payment-service", "PAYMENT_DESIGNATE_PAYOUT_ACCOUNTS")
        self.every_instance("payment-service", "does not seed", self.seed_answers(True))
        self.stack.roll("money-service-jobs", "payment-service-jobs")
        expect(self.stopped()["stopped"], True, "the stop after the instances started again")

    def job(self, service, name):
        url = f"{ADMIN}/api/{service}/{service}/jobs/{name}"
        last = lambda: ((self.people.call(self.operator(), "GET", url)[1].get("lastRun") or {}).get("runId") or 0)
        before = last()

        def asked():
            status, answer = self.people.call(self.operator(), "POST", f"{url}/run-now", {
                **self.people.reason(f"runs {name}"), "requestKey": f"rehearsal-{secrets.token_hex(8)}"}, expect=(200, 409))
            if status == 409 and answer.get("error") not in ("JOB_RUNNING",):
                raise Unexpected(f"the run of {name}", status, answer)
            return status == 200
        self.wait(f"a run of {name} that could be asked for", asked)

        def ended():
            _, read = self.people.call(self.operator(), "GET", url)
            run = read.get("lastRun") or {}
            return run if (run.get("runId") or 0) > before and not read.get("openRun") and "RUN_ASKED" not in read["states"] else None
        return self.wait(f"the run of {name}", ended)

    def merchant_read(self, merchant):
        return self.people.call(merchant.person, "GET", f"{WEB}/api/payment/merchants/{merchant.id}")[1]

    def payout_account(self, merchant, reader=None, expect_status=(200,)):
        return self.people.call(reader or merchant.person, "GET",
                                f"{WEB}/api/banking/banking/payout-accounts/{merchant.id}", expect=expect_status)

    def admit_the_merchants(self):
        self.payer = self.people.join("customer")
        self.plain = self.people.merchant()
        self.large = self.people.merchant()
        self.late = self.people.merchant(BANK_NOT_LISTED)

        def designated():
            self.job("payment", "designate-first-payout-accounts")
            states = [self.merchant_read(merchant)["payoutAccount"]["state"] for merchant in (self.plain, self.large, self.late)]
            return states == ["DESIGNATED", "DESIGNATED", "REFUSED"]
        self.wait("the first payout accounts of the three merchants", designated)
        _, account = self.payout_account(self.plain)
        expect((account["bankCode"], account["revision"], account["source"]), (LISTED_BANK[1], 1, "ADMISSION"),
               "the first payout account of a merchant")
        if self.plain.account in str(account) or not self.plain.account.endswith(account["bankAccountNumber"][-4:]):
            raise Failed(f"the payout account shows more than its last four characters: {account}")
        self.eligible_at = datetime.fromisoformat(account["eligibleAt"])
        local = self.eligible_at.astimezone(self.zone)
        expect((local.hour, local.minute, local.weekday() < SATURDAY), (9, 0, True), "the hour a payout account is eligible from")
        if self.eligible_at - self.now() < timedelta(days=1):
            raise Failed(f"the payout account is eligible at {self.eligible_at}, less than a day after now")
        _, refused = self.payout_account(self.plain, self.large.person, (403,))
        expect(refused.get("error"), "NOT_YOUR_MEMBERSHIP", "the payout account of another merchant")
        self.payout_account(self.late, expect_status=(404,))
        change = f"{WEB}/api/banking/banking/payout-accounts/{self.large.id}"
        another = {"bankCode": LISTED_BANK[1], "bankAccountNumber": f"{self.large.account}-2", "expectedRevision": 1}
        _, refused = self.people.call(self.plain.person, "PUT", change, another, expect=(403,))
        expect(refused.get("error"), "NOT_YOUR_MEMBERSHIP", "a change of the payout account of another merchant")
        _, changed = self.people.call(self.large.person, "PUT", change, another)
        self.large_account = another["bankAccountNumber"]
        expect((changed["revision"], changed["source"]), (2, "MERCHANT"), "the payout account a merchant changed")
        expect(self.payout_account(self.large)[1]["revision"], 2, "the payout account that is read after the change")

    def pay_and_wait_a_day(self):
        self.people.top_up(self.payer, 5_000_000)
        self.payments["plain"] = [self.people.pay(self.payer, self.plain, price) for price in (300_000, 200_000)]
        self.payments["large"] = [self.people.pay(self.payer, self.large, 1_200_000)]
        self.payments["late"] = [self.people.pay(self.payer, self.late, 100_000)]
        self.move(self.eligible_at - timedelta(days=1, hours=-1), reconciled=False)
        named = f"{WEB}/api/payment/merchants/{self.late.id}/payout-account"
        own = {"bankCode": LISTED_BANK[1], "bankAccountNumber": f"{self.late.account}-own"}
        _, refused = self.people.call(self.plain.person, "PUT", named, own, expect=(403,))
        expect(refused.get("error"), "NOT_YOUR_MEMBERSHIP", "naming the first payout account of another merchant")
        self.people.call(self.late.person, "PUT", named, own)
        self.late_account = own["bankAccountNumber"]

        def designated():
            self.job("payment", "designate-first-payout-accounts")
            status, account = self.payout_account(self.late, expect_status=(200, 404))
            return account if status == 200 else None
        account = self.wait("the payout account the refused merchant named itself", designated)
        self.late_eligible_at = datetime.fromisoformat(account["eligibleAt"])
        if self.late_eligible_at <= self.eligible_at:
            raise Failed(f"an account named a day later is eligible at {self.late_eligible_at}, not after {self.eligible_at}")

    def move(self, to, reconciled=True):
        clock.move(self.stack, to)
        self.moved_at.append(to)
        if reconciled:
            self.wait("a reconciliation of the ledger after the clock moved", self.reconciled_since_the_move, 180)

    def reconciled_since_the_move(self):
        return self.stack.number("money", "SELECT count(*) FROM ledger_reconciliation_run WHERE outcome <> 'RUNNING' "
                                 f"AND started_at >= '{self.moved_at[-1].isoformat()}'") > 0

    def batch_attempts(self):
        return self.stack.number("banking", "SELECT count(*) FROM payout_batch_attempt")

    def switch_on_the_batches(self):
        self.move(self.eligible_at - timedelta(minutes=30))
        expect(self.stopped()["stopped"], True, "the stop on the morning of the payout")
        self.every_instance("payment-service", "pays by batch before the switch", self.pays_by_batch(False))
        self.stack.switch_on("remittance-service", "REMITTANCE_TRANSFER_PROOFS")
        self.stack.switch_on("banking-service", "BANKING_PREPARE_PAYOUTS", "BANKING_SIMULATE_PAYOUTS")
        self.every_instance("banking-service", "lost the payout accounts", self.accounts_answer(True))
        self.remit()
        self.stack.switch_on("banking-service", "BANKING_DELIVER_PAYOUT_EVIDENCE")
        self.stack.switch_on("payment-service", "PAYMENT_PREPARE_PAYOUTS")
        self.every_instance("payment-service", "does not pay by batch", self.pays_by_batch(True))
        self.stack.switch_on("money-service", "PAYOUT_DECIDING_ROUNDS")
        self.job("payment", BY_BATCH)
        expect(self.batch_attempts(), 0, "the batches at the bank under the stop")

    def remit(self):
        _, answer = self.people.call(self.payer.person, "POST", f"{WEB}/api/remittance/remittance/request", {
            "requestId": f"rehearsal-{secrets.token_hex(8)}", "fromMembershipId": self.payer.id, "amount": 10_000,
            "toBankName": LISTED_BANK[0], "toBankAccountNumber": f"RHS-{self.run}-out", "remittanceType": 1})
        expect(answer.get("remittanceStatus"), "COMPLETED", "a remittance of a member with the preparation of batches on")

    def approve_the_limits(self):
        expect(self.stopped()["stopped"], True, "the stop while the limits are approved")
        limits.approve(self.stack, f"rehearsal-{self.run}")
        expect(self.stack.sql("money", "SELECT round_amount, unresolved_amount FROM payout_total_limit"),
               [[str(limits.TOTAL), str(limits.TOTAL)]], "the total limits of the batches")
        expect(self.stack.sql("money", "SELECT rolcanlogin FROM pg_roles WHERE rolname LIKE 'rehearsal_%' ORDER BY 1"),
               [["f"], ["f"]], "the two logins after the approval")

    def lift_before_nine(self):
        expect(self.batch_attempts(), 0, "the batches at the bank before the stop is lifted")
        self.lift()
        self.lifted_after = self.now()
        self.wait("new payouts to start after the lift", self.payouts_start, 180)
        self.job("payment", BY_BATCH)
        if self.now() >= self.eligible_at:
            raise Failed("the switches took so long that 09:00 passed before the run under the lifted stop")
        expect(self.batch_attempts(), 0, "the batches at the bank before 09:00 and before the account is eligible")
        expect(self.stack.number("money", "SELECT count(*) FROM payout_batch"), 0, "the batches of the ledger before 09:00")

    def statuses(self, name):
        listed = ", ".join(self.payments[name])
        return [row[0] for row in self.stack.sql("payment", f"SELECT payment_status FROM payment WHERE payment_id IN ({listed}) ORDER BY payment_id")]

    def settled(self, name):
        def run():
            self.job("payment", BY_BATCH)
            return set(self.statuses(name)) == {"SETTLED"}
        self.wait(f"the payments of the merchant {name} to settle", run, 240)

    def rows(self, database, statement):
        return self.stack.sql(database, statement)

    def batches_of(self, merchant):
        return self.rows("payment", "SELECT batch_id, amount, coalesce(outcome, '') FROM payout_batch "
                                    f"WHERE merchant_id = {merchant.id} ORDER BY made_at")

    def transfers_to(self, account):
        return self.rows("banking", "SELECT request_id, amount FROM pretend_bank_received_transfer "
                                    f"WHERE to_account = '{account}' ORDER BY transaction_number")

    def entries(self, key):
        return self.stack.number("money", f"SELECT count(*) FROM ledger_entry WHERE entry_key = '{key}'")

    def flow_of(self, payment):
        def ended():
            status, flow = self.people.call(self.operator(), "GET",
                                            f"{ADMIN}/api/event-flow/flows/SETTLEMENT/settlement-{payment}", expect=(200, 404))
            return status == 200 and flow["status"] == "SUCCEEDED" and [step["step"] for step in flow["steps"]]
        expect(self.wait(f"the flow of the payout of payment {payment}", ended), SETTLEMENT_STEPS, f"the steps of payment {payment}")

    def paid_by(self, batch, amount, account, payments):
        expect(self.rows("banking", f"SELECT answer FROM payout_batch_bank_evidence WHERE batch_id = '{batch}'"), [["LANDED"]],
               f"the evidence of the bank for batch {batch}")
        expect(self.rows("banking", "SELECT amount, to_account FROM pretend_bank_received_transfer "
                                    f"WHERE request_id = 'payout-batch-{batch}'"), [[str(amount), account]],
               f"the transfer of batch {batch}")
        expect(self.rows("money", f"SELECT amount, closed_as FROM payout_batch WHERE batch_id = '{batch}'"), [[str(amount), "MOVED"]],
               f"batch {batch} at the ledger")
        expect(self.entries(f"confirmed:payout-batch:{batch}"), 1, f"the entry of batch {batch}")
        for payment in payments:
            expect(self.entries(f"confirmed:payout:{payment}"), 1, f"the entry of the payout of payment {payment}")
            self.flow_of(payment)

    def waits(self):
        _, read = self.people.call(self.operator(), "GET", f"{ADMIN}/api/payment/payment/payout-progress/waits")
        expect(read["paysByBatch"], True, "what the progress says about the switch")
        return {wait["merchantId"]: (wait["reason"], wait["amount"]) for wait in read["waits"]}

    def waits_above_the_maximum(self):
        expect(self.waits().get(self.large.id), ("OVER_THE_MAXIMUM", payout_of(1_200_000)), "the wait of the merchant above the limit")
        expect(self.statuses("large"), ["PAID"], "the payment of the merchant above the limit")
        expect(self.stack.number("money", f"SELECT count(*) FROM payout_batch WHERE merchant_id = {self.large.id}"), 0,
               "the batches of the merchant above the limit at the ledger")
        expect(self.transfers_to(self.large_account), [], "the transfers to the merchant above the limit")

    def pay_by_batch(self):
        self.move(self.eligible_at + timedelta(minutes=1))
        self.wait("new payouts to start after 09:00", self.payouts_start, 180)
        self.settled("plain")
        expect([batch[1:] for batch in self.batches_of(self.plain)], [[str(payout_of(300_000) + payout_of(200_000)), "MOVED"]],
               "the one batch of the two payments of a merchant")
        self.paid_by(self.batches_of(self.plain)[0][0], payout_of(300_000) + payout_of(200_000), self.plain.account,
                     self.payments["plain"])
        self.waits_above_the_maximum()
        expect(self.statuses("late"), ["PAID"], "the payment of the merchant whose account is not eligible yet")
        expect(self.transfers_to(self.late_account), [], "the transfers to an account that is not eligible yet")

    def settle_without_a_transfer(self):
        refunded = self.payments["plain"][0]
        _, refund = self.people.call(self.operator(), "POST", f"{ADMIN}/api/payment/payments/{refunded}/refunds", {
            "amount": 100_000, "expectedRefundableAmount": 300_000, "memo": f"rehearsal {self.run}",
            "reason": "REQUESTED_BY_CUSTOMER", "reference": f"rehearsal-{self.run}"}, expect=(200, 201),
            key=f"rehearsal-{self.run}-refund")
        expect((refund["refundStatus"], refund["afterPayout"], refund["merchantShare"]), ("SUCCEEDED", True, payout_of(100_000)),
               "a refund after the payout")
        self.payments["offset"] = [self.people.pay(self.payer, self.plain, price) for price in (50_000, 200_000)]
        self.move(self.late_eligible_at + timedelta(minutes=1))
        self.wait("new payouts to start on the next banking day", self.payouts_start, 180)
        self.settled("offset")
        self.settled("late")
        listed = ", ".join(self.payments["offset"])
        expect(self.rows("payment", f"SELECT payout_owed, payout_offset FROM payment WHERE payment_id IN ({listed}) ORDER BY payment_id"),
               [[str(payout_of(50_000)), str(payout_of(50_000))], [str(payout_of(200_000)), str(payout_of(100_000) - payout_of(50_000))]],
               "what the two payments after the refund keep back")
        rest = payout_of(200_000) + payout_of(50_000) - payout_of(100_000)
        first, second = self.batches_of(self.plain)
        expect(second[1:], [str(rest), "MOVED"], "the batch after the refund")
        self.paid_by(second[0], rest, self.plain.account, self.payments["offset"][1:])
        expect(self.transfers_to(self.plain.account), [[f"payout-batch-{first[0]}", first[1]], [f"payout-batch-{second[0]}", str(rest)]],
               "every transfer to the merchant, none for the payment the offset took whole")
        early, paid = self.batches_of(self.late)
        expect(self.rows("money", f"SELECT closed_as FROM payout_batch WHERE batch_id = '{early[0]}'"), [["NOT_SENT"]],
               "the batch made before the account was eligible")
        self.paid_by(paid[0], payout_of(100_000), self.late_account, self.payments["late"])
        expect(self.transfers_to(self.late_account), [[f"payout-batch-{paid[0]}", str(payout_of(100_000))]],
               "the one transfer to the account that became eligible")
        self.waits_above_the_maximum()

    def find_no_batch_on_a_saturday(self):
        self.payments["saturday"] = [self.people.pay(self.payer, self.plain, 30_000)]
        today = self.now().astimezone(self.zone)
        saturday = (today + timedelta(days=(SATURDAY - today.weekday()) % 7 or 7)).replace(hour=10, minute=0, second=0, microsecond=0)
        made = lambda: (self.stack.number("payment", "SELECT count(*) FROM payout_batch"), self.batch_attempts(),
                        self.stack.number("money", "SELECT count(*) FROM payout_batch"))
        before = made()
        self.move(saturday.astimezone(timezone.utc))
        expect(self.now().astimezone(self.zone).weekday(), SATURDAY, "the day the clock shows")
        for _ in range(2):
            self.job("payment", BY_BATCH)
        expect(made(), before, "the batches after two runs on a Saturday")
        expect(self.statuses("saturday"), ["PAID"], "a payment that waits for Monday")

    def count_the_invariants(self):
        counted = {}
        moved = sorted(row[0] for row in self.rows("payment", "SELECT batch_id FROM payout_batch WHERE outcome = 'MOVED'"))
        counted["payments in more than one batch that moved"] = self.stack.number(
            "payment", "SELECT count(*) FROM (SELECT payment_id FROM payout_batch_payment JOIN payout_batch USING (batch_id) "
                       "WHERE outcome = 'MOVED' GROUP BY payment_id HAVING count(*) > 1) AS twice")
        counted["batches with more than one answer of the bank"] = self.stack.number(
            "banking", "SELECT count(*) FROM (SELECT batch_id FROM payout_batch_bank_evidence WHERE answer NOT IN ('NO_ANSWER', 'STILL_PROCESSING') "
                       "GROUP BY batch_id HAVING count(*) > 1) AS twice")
        expect(sorted(row[0] for row in self.rows("banking", "SELECT batch_id FROM payout_batch_bank_evidence WHERE answer = 'LANDED'")),
               moved, "the batches the bank paid against the batches payment-service moved")
        expect(sorted(row[0] for row in self.rows("money", "SELECT batch_id FROM payout_batch WHERE closed_as = 'MOVED'")),
               moved, "the batches the ledger moved against the batches payment-service moved")
        expect(sorted(row[0] for row in self.rows("banking", "SELECT request_id FROM pretend_bank_received_transfer "
                                                             "WHERE request_id LIKE 'payout-batch-%' AND money_moved")),
               [f"payout-batch-{batch}" for batch in moved], "the transfers of batches at the bank")
        counted["attempts of the old sender"] = self.stack.number("banking", "SELECT count(*) FROM payout_attempt")
        counted["transfers of the old sender after the closure"] = self.transfers_of_the_old_sender() - self.old_transfers
        counted["batches the bank answered before the account was eligible"] = self.stack.number(
            "banking", "SELECT count(*) FROM payout_batch_bank_evidence AS evidence JOIN payout_batch_attempt AS attempt USING (batch_id) "
                       "JOIN payout_designation AS designation ON designation.merchant_id = attempt.merchant_id "
                       "AND designation.revision = attempt.designation_revision WHERE evidence.recorded_at < designation.eligible_at")
        eligible_from = {account: datetime.fromisoformat(since) for account, since in self.rows(
            "banking", "SELECT account_id, min(eligible_at) FROM payout_designation GROUP BY account_id")}
        counted["batches granted before the account was eligible"] = len(
            [granted for granted in self.rows("money", "SELECT account_id, recorded_at FROM payout_batch_reservation")
             if datetime.fromisoformat(granted[1]) < eligible_from[granted[0]]])
        counted["batches at the bank under the stop"] = self.stack.number(
            "banking", f"SELECT count(*) FROM payout_batch_attempt WHERE recorded_at <= '{self.lifted_after.isoformat()}'")
        counted["batches granted under the stop"] = self.stack.number(
            "money", f"SELECT count(*) FROM payout_batch_reservation WHERE recorded_at <= '{self.lifted_after.isoformat()}'")
        counted["batches granted above the limit of one batch"] = self.stack.number(
            "money", f"SELECT count(*) FROM payout_batch_reservation WHERE amount > {limits.ONE_BATCH}")
        counted["amounts above the total limit"] = self.stack.number(
            "money", f"SELECT count(*) FROM payout_usage WHERE round_amount > {limits.TOTAL} OR unresolved_amount > {limits.TOTAL}")
        granted = self.rows("money", "SELECT reservation.amount, batch.closed_as IS NULL, reservation.round_id = usage.round_id "
                                     "FROM payout_batch_reservation AS reservation JOIN payout_batch AS batch USING (batch_id) "
                                     "CROSS JOIN payout_usage AS usage")
        expect(self.rows("money", "SELECT round_amount, unresolved_amount FROM payout_usage"),
               [[str(sum(int(amount) for amount, _, of_the_round in granted if of_the_round == "t")),
                 str(sum(int(amount) for amount, open, _ in granted if open == "t"))]],
               "what the round used against the batches granted in it, and what is unresolved against those without an end")
        counted["instances of the ledger that decided no round after the lift"] = 2 - self.stack.number("money", ROUNDS_DECIDED.format(
            lifted=self.lifted_after.isoformat()))
        counted["reconciliations of the ledger that did not pass"] = self.stack.number(
            "money", RECONCILIATIONS_THAT_DID_NOT_PASS)
        expect(self.rows("money", LAST_RECONCILIATION), [["PASS"]],
               "the last reconciliation of the ledger")
        expect(self.job("payment", "check-payments-against-the-ledger")["result"], "PASS", "the check of the payments against the ledger")
        counted["findings of the check of the payments that are open"] = self.stack.number(
            "payment", "SELECT count(*) FROM payment_ledger_finding WHERE cleared_at IS NULL")
        reconciliation = f"{SETTLEMENT}/api/payment/settlement/merchant-reconciliation"
        for merchant in (self.plain, self.large, self.late):
            _, again = self.people.call(self.manager(), "POST", f"{reconciliation}/{merchant.id}/reconcile-again",
                                        self.people.reason("reconciles the merchant again"))
            expect((again["status"], again["mismatches"]), ("RECONCILED", []), f"the reconciliation of merchant {merchant.id}")
        counted["mismatches of the reconciliation of the merchants"] = len(
            self.people.call(self.manager(), "GET", reconciliation)[1]["mismatches"])
        for what, found in counted.items():
            print(f"rehearsal:        {found} {what}")
        broken = {what: found for what, found in counted.items() if found}
        if broken:
            raise Failed(f"the invariants do not hold: {broken}")
