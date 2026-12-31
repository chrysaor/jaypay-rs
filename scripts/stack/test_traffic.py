import base64
import datetime
import json
import os
import random
import tempfile
import types
import unittest
from unittest import mock
from zoneinfo import ZoneInfo

import business_number
from traffic import (
    operator_asks_payout_again,
    generated_credential,
    PLANNED,
    staff_desk,
    SAME_REQUEST_TRIES,
    SCENARIOS,
    EXPLAINS,
    ConfigError,
    Op,
    Traffic,
    earliest_payout,
    expected_balances,
    explain,
    held_for_a_batch,
    load_config,
    named_answer,
    pick,
    render,
    sent_until_answered,
    verdict,
)

SCRIPTS = os.path.dirname(os.path.abspath(__file__))


def default_config(**overrides):
    with open(os.path.join(SCRIPTS, "traffic.json")) as file:
        return load_config(json.load(file), overrides)


class ConfigTest(unittest.TestCase):
    def test_the_default_configuration_is_valid_and_names_only_scenarios_that_exist(self):
        config = default_config()
        self.assertGreater(config.rate, 0)
        self.assertTrue(set(config.normal) <= set(SCENARIOS))
        self.assertTrue(set(config.faults) <= set(SCENARIOS))
        self.assertTrue(all(SCENARIOS[name].fault for name in config.faults))
        self.assertTrue(all(not SCENARIOS[name].fault for name in config.normal))

    def test_the_command_line_overrides_the_file(self):
        config = default_config(rate=0.5, duration=30, seed=7, fault_share=0.25)
        self.assertEqual((config.rate, config.duration, config.seed, config.fault_share), (0.5, 30, 7, 0.25))

    def test_refuses_a_rate_a_duration_or_a_share_out_of_range(self):
        for bad in ({"rate": 0}, {"rate": 51}, {"duration": 0}, {"fault_share": 1.5}, {"fault_share": -0.1}, {"settle_timeout": 0}):
            with self.subTest(bad=bad), self.assertRaises(ConfigError):
                default_config(**bad)

    def test_refuses_an_unknown_scenario_and_names_why_a_planned_one_cannot_run_yet(self):
        with open(os.path.join(SCRIPTS, "traffic.json")) as file:
            raw = json.load(file)
        raw["normal"]["dance"] = 1
        with self.assertRaisesRegex(ConfigError, "dance"):
            load_config(raw, {})
        raw["normal"].pop("dance")
        planned = next(iter(PLANNED))
        raw["faults"][planned] = 1
        with self.assertRaisesRegex(ConfigError, PLANNED[planned]):
            load_config(raw, {})

    def test_refuses_a_fault_among_the_normal_scenarios(self):
        with open(os.path.join(SCRIPTS, "traffic.json")) as file:
            raw = json.load(file)
        fault = next(name for name, scenario in SCENARIOS.items() if scenario.fault)
        raw["normal"][fault] = 1
        with self.assertRaisesRegex(ConfigError, fault):
            load_config(raw, {})


class PickTest(unittest.TestCase):
    def test_the_same_seed_picks_the_same_scenarios(self):
        config = default_config(seed=42)
        first = [pick(random.Random(config.seed), config) for _ in range(1)]
        rng_a, rng_b = random.Random(42), random.Random(42)
        self.assertEqual([pick(rng_a, config) for _ in range(200)], [pick(rng_b, config) for _ in range(200)])
        self.assertEqual(len(first), 1)

    def test_the_share_of_faults_follows_the_configuration(self):
        config = default_config(fault_share=0.2)
        rng = random.Random(1)
        picks = [pick(rng, config) for _ in range(5000)]
        faults = sum(1 for name in picks if SCENARIOS[name].fault)
        self.assertAlmostEqual(faults / len(picks), 0.2, delta=0.03)

    def test_no_fault_is_picked_at_a_share_of_zero(self):
        config = default_config(fault_share=0)
        rng = random.Random(3)
        self.assertFalse(any(SCENARIOS[pick(rng, config)].fault for _ in range(500)))


def op(kind, request_id, member, amount, **fields):
    return Op(kind=kind, request_id=request_id, member=member, amount=amount, **fields)


class ExpectedBalancesTest(unittest.TestCase):
    def test_sums_the_effects_of_the_final_states(self):
        ops = [
            op("top_up", "t1", "1", 50000),
            op("top_up", "t2", "1", 50000),
            op("remittance", "r1", "1", 3000, to_member="2"),
            op("remittance", "r2", "1", 2000, to_bank="1-refused"),
            op("remittance", "r3", "1", 1000, to_bank="9"),
            op("payment", "p1", "2", 4500, merchant="5"),
            op("payment", "p2", "2", 99999, merchant="5"),
        ]
        statuses = {"t1": "SUCCEEDED", "t2": "FAILED", "r1": "COMPLETED", "r2": "FAILED", "r3": "TRANSFERRING", "p1": "PAID", "p2": "FAILED"}
        balances, uncertain = expected_balances(ops, statuses)
        self.assertEqual(balances, {"1": 50000 - 3000 - 1000, "2": 3000 - 4500, "5": 0})
        self.assertEqual(uncertain, {})

    def test_a_refunded_transfer_gives_the_money_back_and_a_debited_one_to_a_member_keeps_it_away(self):
        ops = [op("remittance", "r1", "1", 700, to_bank="9"), op("remittance", "r2", "1", 300, to_member="2")]
        balances, _ = expected_balances(ops, {"r1": "REFUNDED", "r2": "DEBITED"})
        self.assertEqual(balances, {"1": -300, "2": 0})

    def test_a_request_whose_state_cannot_tell_the_wallet_makes_its_members_uncertain(self):
        ops = [
            op("remittance", "r1", "1", 700, to_member="2"),
            op("payment", "p1", "3", 100, merchant="5"),
            op("top_up", "t1", "4", 100),
        ]
        balances, uncertain = expected_balances(ops, {"r1": "REQUESTED", "p1": "REQUESTED", "t1": "PENDING"})
        self.assertEqual(uncertain, {"1": ["r1"], "2": ["r1"], "3": ["p1"]})
        self.assertEqual(balances["4"], 0)

    def test_a_transfer_the_bank_refused_but_moved_costs_the_sender_and_one_it_paid_after_the_refund_does_not(self):
        ops = [
            op("remittance", "r1", "1", 700, to_bank="9-refused-moved", fault="send_to_bank_refused_but_moved"),
            op("remittance", "r2", "1", 300, to_bank="9-pays-late", fault="send_to_bank_paid_late"),
            op("payment", "p1", "2", 500, merchant="5", fault="pay_refused_but_moved_payout_account"),
        ]
        balances, uncertain = expected_balances(ops, {"r1": "COMPLETED", "r2": "REFUNDED", "p1": "SETTLED"})
        self.assertEqual((balances, uncertain), ({"1": -700, "2": -500, "5": 0}, {}))

    def test_a_request_that_was_refused_before_it_was_stored_moves_nothing(self):
        ops = [op("payment", "p1", "3", 100, merchant="5", answer="MERCHANT_SUSPENDED")]
        balances, uncertain = expected_balances(ops, {})
        self.assertEqual((balances, uncertain), ({"3": 0, "5": 0}, {}))

    def test_a_stored_request_that_is_missing_from_the_lists_is_uncertain(self):
        ops = [op("remittance", "r1", "1", 700, to_member="2", answer="COMPLETED")]
        _, uncertain = expected_balances(ops, {})
        self.assertEqual(uncertain, {"1": ["r1"], "2": ["r1"]})


class ExplainTest(unittest.TestCase):
    def test_a_leftover_of_an_injected_fault_is_explained_and_any_other_is_not(self):
        ops = [
            op("top_up", "t1", "1", 100, fault="top_up_bank_no_answer"),
            op("top_up", "t2", "1", 100, fault="top_up_bank_no_answer"),
            op("remittance", "r1", "1", 100, to_bank="9-processing", fault="send_to_bank_no_answer"),
            op("payment", "p1", "2", 100, merchant="5", fault="pay_switched_off_merchant"),
            op("payment", "p2", "2", 100, merchant="6"),
            op("remittance", "r2", "1", 100, to_member="2"),
        ]
        leftovers = [
            {"kind": "top_up", "id": "t1", "request_id": "t1", "state": "PENDING"},
            {"kind": "top_up", "id": "t2", "request_id": "t2", "state": "ROLLBACK_UNCONFIRMED"},
            {"kind": "remittance_review", "id": "40", "request_id": "r1", "state": "BANK_STILL_PROCESSING"},
            {"kind": "unpaid_payment", "id": "71", "request_id": "p1", "state": "MERCHANT_SWITCHED_OFF"},
            {"kind": "unpaid_payment", "id": "72", "request_id": "p2", "state": "NOT_TRIED"},
            {"kind": "remittance", "id": "41", "request_id": "r2", "state": "DEBITED"},
            {"kind": "remittance", "id": "m9", "request_id": "unknown", "state": "DEBITED"},
        ]
        explained, unexplained = explain(leftovers, ops)
        self.assertEqual([item["id"] for item in explained], ["t1", "t2", "40", "71"])
        self.assertEqual([item["id"] for item in unexplained], ["72", "41", "m9"])
        self.assertEqual([item["fault"] for item in explained], ["top_up_bank_no_answer", "top_up_bank_no_answer", "send_to_bank_no_answer", "pay_switched_off_merchant"])

    def test_a_payment_to_a_merchant_without_an_account_is_refused_at_the_request_and_explains_no_leftover(self):
        ops = [op("payment", "p1", "2", 100, merchant="5", fault="pay_merchant_without_account", answer="INVALID_MERCHANT")]
        leftovers = [{"kind": "unpaid_payment", "id": "71", "request_id": "p1", "state": "NOT_TRIED"}]
        explained, unexplained = explain(leftovers, ops)
        self.assertEqual((explained, [item["id"] for item in unexplained]), ([], ["71"]))
        self.assertEqual(expected_balances(ops, {}), ({"2": 0, "5": 0}, {}))

    def test_a_fault_explains_only_the_leftovers_it_can_leave(self):
        ops = [op("top_up", "t1", "1", 100, fault="top_up_bank_refuses")]
        _, unexplained = explain([{"kind": "top_up", "id": "t1", "request_id": "t1", "state": "PENDING"}], ops)
        self.assertEqual(len(unexplained), 1)

    def test_a_mismatch_of_a_merchant_is_explained_only_by_a_fault_of_a_payment_to_that_merchant(self):
        ops = [
            op("payment", "p1", "2", 100, merchant="5", fault="pay_late_paid_payout_account"),
            op("payment", "p2", "2", 100, merchant="6", fault="pay_switched_off_merchant"),
        ]
        leftovers = [
            {"kind": "merchant_mismatch", "id": "9", "merchant": "5", "state": "SETTLED_PAYOUTS"},
            {"kind": "merchant_mismatch", "id": "10", "merchant": "6", "state": "SETTLED_PAYOUTS"},
            {"kind": "merchant_mismatch", "id": "11", "merchant": "7", "state": "FEES"},
        ]
        explained, unexplained = explain(leftovers, ops)
        self.assertEqual([item["id"] for item in explained], ["9"])
        self.assertEqual([item["id"] for item in unexplained], ["10", "11"])

    def test_the_states_the_fake_bank_reaches_by_an_account_number_are_explained_by_their_faults(self):
        ops = [
            op("remittance", "r1", "1", 100, to_bank="9-refused-moved", fault="send_to_bank_refused_but_moved"),
            op("remittance", "r2", "1", 100, to_bank="9-pays-late", fault="send_to_bank_paid_late"),
            op("payment", "p1", "2", 100, merchant="5", fault="pay_refused_but_moved_payout_account"),
            op("payment", "p2", "2", 100, merchant="6", fault="pay_late_paid_payout_account"),
            op("remittance", "r3", "1", 100, to_bank="9-refused-limit-exceeded", fault="send_to_bank_refused_with_code"),
        ]
        leftovers = [
            {"kind": "remittance_review", "id": "40", "request_id": "r1", "state": "BANK_ANSWER_MISMATCH"},
            {"kind": "remittance_review", "id": "41", "request_id": "r2", "state": "REFUNDED_BUT_PAID"},
            {"kind": "payout", "id": "70", "request_id": "p1", "state": "PAID_DESPITE_REFUSAL"},
            {"kind": "payout", "id": "71", "request_id": "p2", "state": "CLOSED_BUT_PAID"},
            {"kind": "remittance_review", "id": "42", "request_id": "r3", "state": "BANK_ANSWER_MISMATCH"},
        ]
        explained, unexplained = explain(leftovers, ops)
        self.assertEqual([item["id"] for item in explained], ["40", "41", "70", "71"])
        self.assertEqual([item["id"] for item in unexplained], ["42"])

    def test_every_fault_with_a_weight_by_default_has_its_explanation(self):
        config = default_config()
        self.assertEqual(sorted(name for name in config.faults if name not in EXPLAINS), [])


LEDGER = {"difference": 0, "unbalancedEntries": 0, "mismatchedWalletCount": 0, "mismatchedWallets": []}


class VerdictTest(unittest.TestCase):
    def passing(self, **changes):
        inputs = {
            "ledger": LEDGER,
            "mismatches": [],
            "wallets": {"1": 100, "2": 0},
            "expected": {"1": 100, "2": 0},
            "uncertain": {},
            "explained": [{"kind": "top_up", "id": "t1", "fault": "top_up_bank_no_answer"}],
            "unexplained": [],
            "injected": {"top_up_bank_no_answer": 1},
            "members": {"1", "2"},
        }
        inputs.update(changes)
        return verdict(**inputs)

    def failed(self, report):
        return [check["name"] for check in report["checks"] if not check["ok"]]

    def test_passes_when_every_equation_holds(self):
        report = self.passing()
        self.assertTrue(report["ok"])
        self.assertEqual(self.failed(report), [])
        self.assertEqual(report["leftovers"]["explained"], 1)

    def test_fails_on_a_ledger_that_does_not_reconcile(self):
        for ledger in ({**LEDGER, "difference": 5}, {**LEDGER, "unbalancedEntries": 1}, {**LEDGER, "mismatchedWalletCount": 1}):
            with self.subTest(ledger=ledger):
                self.assertEqual(self.failed(self.passing(ledger=ledger)), ["ledger"])

    def test_fails_on_a_ledger_it_could_not_read(self):
        self.assertEqual(self.failed(self.passing(ledger=None)), ["ledger"])

    def test_fails_on_an_open_mismatch_of_a_merchant_and_names_it(self):
        report = self.passing(mismatches=[{"merchantId": "5", "equation": "FEES", "expected": 3, "found": 2, "mismatchId": 9}])
        self.assertEqual(self.failed(report), ["merchant reconciliation"])
        self.assertIn("5", json.dumps(report["checks"]))

    def test_a_mismatch_that_was_open_before_the_run_is_listed_but_does_not_fail(self):
        earlier = {"merchantId": "5", "equation": "FEES", "expected": 3, "found": 2, "mismatchId": 9, "firstSeenAt": "2026-12-06T22:35:07.968141Z"}
        later = {**earlier, "mismatchId": 10, "firstSeenAt": "2026-12-07T03:20:00.5Z"}
        report = self.passing(mismatches=[earlier], since="2026-12-07T03:19:13Z")
        self.assertEqual(self.failed(report), [])
        self.assertEqual([item["mismatchId"] for item in report["checks"][1]["detail"]["open before the run"]], [9])
        self.assertIn("1 open before the run", render(report))
        report = self.passing(mismatches=[earlier, later], since="2026-12-07T03:19:13Z")
        self.assertEqual(self.failed(report), ["merchant reconciliation"])
        self.assertEqual([item["mismatchId"] for item in report["checks"][1]["detail"]["found by the run"]], [10])

    def test_a_mismatch_without_the_time_it_was_first_seen_counts_as_found_by_the_run(self):
        report = self.passing(mismatches=[{"merchantId": "5", "equation": "FEES", "expected": 3, "found": 2, "mismatchId": 9}], since="2026-12-07T03:19:13Z")
        self.assertEqual(self.failed(report), ["merchant reconciliation"])

    def test_fails_on_a_wallet_that_holds_another_balance_and_names_the_member(self):
        report = self.passing(wallets={"1": 90, "2": 0})
        self.assertEqual(self.failed(report), ["wallets"])
        detail = next(check for check in report["checks"] if check["name"] == "wallets")["detail"]
        self.assertEqual(detail["differ"], [{"membershipId": "1", "expected": 100, "found": 90}])

    def test_a_member_whose_balance_cannot_be_told_is_listed_but_does_not_fail(self):
        report = self.passing(wallets={"1": 90, "2": 0}, uncertain={"1": ["r1"]})
        self.assertEqual(self.failed(report), [])
        detail = next(check for check in report["checks"] if check["name"] == "wallets")["detail"]
        self.assertEqual(detail["not judged"], {"1": ["r1"]})

    def test_fails_on_a_leftover_no_injected_fault_explains_and_lists_its_id(self):
        report = self.passing(unexplained=[{"kind": "remittance", "id": "41", "request_id": "r2", "state": "DEBITED"}])
        self.assertEqual(self.failed(report), ["leftovers"])
        self.assertIn("41", render(report))

    def test_fails_when_explained_leftovers_outnumber_the_injected_faults(self):
        explained = [{"kind": "top_up", "id": f"t{n}", "fault": "top_up_bank_no_answer"} for n in range(2)]
        self.assertEqual(self.failed(self.passing(explained=explained)), ["leftovers"])

    def test_renders_a_table_with_one_line_per_check(self):
        text = render(self.passing(wallets={"1": 90, "2": 0}))
        self.assertRegex(text, r"FAIL\s+wallets")
        self.assertRegex(text, r"ok\s+ledger")


TOKYO = ZoneInfo("Asia/Tokyo")


def in_tokyo(day, hour, minute=0):
    return datetime.datetime(2027, 1, day, hour, minute, tzinfo=TOKYO)


def unpaid(paid_at, payee="9", state="NOT_TRIED", payment="41"):
    return {"kind": "unpaid_payment", "id": payment, "request_id": f"r{payment}", "state": state, "payee": payee,
            "paid_at": paid_at.astimezone(datetime.timezone.utc).isoformat().replace("+00:00", "Z")}


class BatchWaitTest(unittest.TestCase):
    def held(self, leftovers, waits, now):
        return held_for_a_batch(leftovers, waits, now, TOKYO)

    def test_a_payout_is_due_no_sooner_than_nine_of_the_next_weekday_where_the_business_is(self):
        self.assertEqual(earliest_payout(in_tokyo(13, 23, 59), TOKYO), in_tokyo(14, 9))
        self.assertEqual(earliest_payout(in_tokyo(14, 0, 1), TOKYO), in_tokyo(15, 9))
        for friday_to_sunday in (15, 16, 17):
            self.assertEqual(earliest_payout(in_tokyo(friday_to_sunday, 12), TOKYO), in_tokyo(18, 9))
        utc = datetime.datetime(2027, 1, 13, 15, 30, tzinfo=datetime.timezone.utc)
        self.assertEqual(earliest_payout(utc, TOKYO), in_tokyo(15, 9))

    def test_a_payment_whose_payout_day_has_not_come_waits_for_it_and_is_no_leftover(self):
        waiting = unpaid(in_tokyo(13, 12))
        held, rest = self.held([waiting], {}, in_tokyo(14, 8, 59))
        self.assertEqual((held, rest), ([{**waiting, "wait": "PAYOUT_DAY_NOT_COME"}], []))
        held, rest = self.held([unpaid(in_tokyo(15, 12))], {}, in_tokyo(17, 20))
        self.assertEqual(([item["wait"] for item in held], rest), (["PAYOUT_DAY_NOT_COME"], []))

    def test_a_payment_past_its_day_is_held_only_while_its_merchant_waits_for_a_payout_account(self):
        late = unpaid(in_tokyo(13, 12))
        held, rest = self.held([late], {"9": "ACCOUNT_NOT_REGISTERED"}, in_tokyo(14, 9))
        self.assertEqual((held, rest), ([{**late, "wait": "ACCOUNT_NOT_REGISTERED"}], []))

    def test_a_payment_past_its_day_that_nothing_names_stays_a_leftover(self):
        late = unpaid(in_tokyo(13, 12))
        self.assertEqual(self.held([late], {}, in_tokyo(14, 9)), ([], [late]))
        self.assertEqual(self.held([late], {"8": "ACCOUNT_NOT_REGISTERED"}, in_tokyo(14, 9)), ([], [late]))

    def test_any_other_wait_of_a_merchant_stays_a_leftover_and_names_the_wait(self):
        late = unpaid(in_tokyo(13, 12))
        for reason in ("BLOCKED", "OVER_THE_MAXIMUM", "LEDGER_NOT_ANSWERED", "ACCOUNT_NOT_ANSWERED", "OPEN_BATCH", "HOLIDAYS_NOT_LISTED"):
            with self.subTest(reason=reason):
                self.assertEqual(self.held([late], {"9": reason}, in_tokyo(14, 9)), ([], [{**late, "state": f"NOT_TRIED, {reason}"}]))

    def test_a_payment_that_waits_for_anything_but_its_first_payout_is_never_held_for_a_batch(self):
        for state in ("MERCHANT_SWITCHED_OFF", "PAYOUT_UNCONFIRMED", "PAYOUT_REFUSED", "PAYMENT_DEBIT_NOT_IN_LEDGER", "MERCHANT_PAYOUTS_STOPPED"):
            with self.subTest(state=state):
                other = unpaid(in_tokyo(13, 12), state=state)
                self.assertEqual(self.held([other], {"9": "ACCOUNT_NOT_REGISTERED"}, in_tokyo(13, 13)), ([], [other]))

    def test_nothing_is_held_on_a_stack_that_does_not_pay_by_batch_and_other_leftovers_pass_through(self):
        waiting = unpaid(in_tokyo(13, 12))
        review = {"kind": "remittance_review", "id": "7", "request_id": "r7", "state": "BANK_STILL_PROCESSING"}
        self.assertEqual(self.held([waiting, review], None, in_tokyo(13, 13)), ([], [waiting, review]))
        self.assertEqual(self.held([review, waiting], {}, in_tokyo(13, 13)), ([{**waiting, "wait": "PAYOUT_DAY_NOT_COME"}], [review]))

    def test_a_payment_whose_time_cannot_be_read_stays_a_leftover(self):
        broken = {**unpaid(in_tokyo(13, 12)), "paid_at": None}
        self.assertEqual(self.held([broken], {"9": "ACCOUNT_NOT_REGISTERED"}, in_tokyo(13, 13)), ([], [broken]))

    def test_the_report_counts_the_held_payments_by_what_they_wait_for_and_still_fails_on_a_leftover(self):
        held = [{**unpaid(in_tokyo(13, 12), payment=str(n)), "wait": wait}
                for n, wait in enumerate(("PAYOUT_DAY_NOT_COME", "PAYOUT_DAY_NOT_COME", "ACCOUNT_NOT_REGISTERED"))]
        report = verdict(LEDGER, [], {}, {}, {}, [], [], {}, set(), for_a_batch=held)
        self.assertTrue(report["ok"])
        self.assertEqual(report["leftovers"]["heldForABatch"], {"ACCOUNT_NOT_REGISTERED": 1, "PAYOUT_DAY_NOT_COME": 2})
        self.assertIn('paid payments held for a batch: {"ACCOUNT_NOT_REGISTERED": 1, "PAYOUT_DAY_NOT_COME": 2}', render(report))
        late = unpaid(in_tokyo(13, 12))
        report = verdict(LEDGER, [], {}, {}, {}, [], [late], {}, set(), for_a_batch=held)
        self.assertFalse(report["ok"])
        self.assertEqual(verdict(LEDGER, [], {}, {}, {}, [], [], {}, set())["leftovers"]["heldForABatch"], {})


class BatchWaitReadTest(unittest.TestCase):
    def traffic(self, pages):
        traffic = Traffic.__new__(Traffic)
        traffic.listed = lambda path: pages.get(path)
        return traffic

    def test_reads_what_every_merchant_waits_for_from_a_stack_that_pays_by_batch(self):
        base = "/payment/payment/payout-progress/waits?size=200"
        traffic = self.traffic({
            base: {"paysByBatch": True, "waits": [{"merchantId": "9", "reason": "ACCOUNT_NOT_REGISTERED"}], "nextAfter": "5.9"},
            f"{base}&after=5.9": {"paysByBatch": True, "waits": [{"merchantId": "8", "reason": "BLOCKED"}], "nextAfter": None},
        })
        self.assertEqual(traffic.batch_waits(), {"9": "ACCOUNT_NOT_REGISTERED", "8": "BLOCKED"})

    def test_a_stack_that_pays_each_payment_alone_or_does_not_answer_holds_nothing_for_a_batch(self):
        base = "/payment/payment/payout-progress/waits?size=200"
        self.assertIsNone(self.traffic({base: {"paysByBatch": False, "waits": [], "nextAfter": None}}).batch_waits())
        self.assertIsNone(self.traffic({}).batch_waits())

    def test_an_unpaid_payment_is_gathered_with_its_merchant_and_the_time_it_was_paid(self):
        traffic = Traffic.__new__(Traffic)
        traffic.members = {"9": None}
        traffic.ops = []
        traffic.payouts = lambda status: []
        rows = {"/payment/settlement/unpaid-payments": [
            {"paymentId": 41, "requestId": "r41", "franchiseId": "9", "reason": "NOT_TRIED", "paidAt": "2027-01-13T03:00:00Z"},
            {"paymentId": 42, "requestId": "r42", "franchiseId": "7", "reason": "NOT_TRIED", "paidAt": "2027-01-13T03:00:00Z"}]}
        traffic.every = lambda path, name, cursor: rows.get(path, [])
        _, leftovers = traffic.gather()
        self.assertEqual(leftovers, [{"kind": "unpaid_payment", "id": "41", "request_id": "r41", "state": "NOT_TRIED",
                                      "payee": "9", "paid_at": "2027-01-13T03:00:00Z"}])

    def test_the_report_counts_what_is_held_for_a_batch_after_the_mismatches_of_the_merchants_were_read(self):
        traffic = Traffic.__new__(Traffic)
        held = [{"kind": "unpaid_payment", "id": "41", "request_id": "r41", "state": "NOT_TRIED", "wait": "PAYOUT_DAY_NOT_COME"}]
        traffic.settle = lambda: ({}, [], [], held)
        traffic.members = {}
        traffic.ops = []
        traffic.answers = []
        traffic.started_at = None
        traffic.run_id = "run"
        traffic.config = types.SimpleNamespace()
        traffic.counts = {}
        traffic.sent_again = 0
        traffic.http = types.SimpleNamespace(throttled=0)
        traffic.listed = lambda path: {"mismatches": []}
        traffic.internal = lambda path: (200, LEDGER)
        traffic.as_staff = lambda method, path, body=None: (200, [])
        self.assertEqual(traffic.check()["leftovers"]["heldForABatch"], {"PAYOUT_DAY_NOT_COME": 1})


class ReportFileTest(unittest.TestCase):
    def test_the_report_is_json(self):
        report = verdict(LEDGER, [], {}, {}, {}, [], [], {}, set())
        with tempfile.TemporaryDirectory() as directory:
            path = os.path.join(directory, "report.json")
            with open(path, "w") as file:
                json.dump(report, file)
            with open(path) as file:
                self.assertTrue(json.load(file)["ok"])


class SentAgainTest(unittest.TestCase):
    def answers(self, *replies):
        waiting = list(replies)
        waits = []
        result = sent_until_answered(lambda: waiting.pop(0), waits.append)
        return result, waits, waiting

    def test_sends_the_same_request_again_when_a_service_asks_for_it(self):
        not_confirmed = (503, {"error": "REMITTANCE_NOT_CONFIRMED", "message": "Send the same request again."})
        (status, reply, repeats), waits, left = self.answers(not_confirmed, not_confirmed, (200, {"remittanceStatus": "COMPLETED"}))
        self.assertEqual((status, reply["remittanceStatus"], repeats), (200, "COMPLETED", 2))
        self.assertEqual(len(waits), 2)
        self.assertEqual(left, [])

    def test_gives_up_after_the_tries_and_answers_with_the_last_reply(self):
        not_confirmed = (503, {"error": "REMITTANCE_NOT_CONFIRMED"})
        (status, reply, repeats), _, left = self.answers(*[not_confirmed] * (SAME_REQUEST_TRIES + 1))
        self.assertEqual((status, repeats), (503, SAME_REQUEST_TRIES - 1))
        self.assertEqual(len(left), 1)

    def test_does_not_repeat_an_answer_that_names_no_error_or_another_status(self):
        for answer in ((503, "upstream connect error"), (500, {"error": "INTERNAL"}), (409, {"error": "NOT_ENOUGH_MONEY"}), (None, None)):
            with self.subTest(answer=answer):
                (status, _, repeats), waits, _ = self.answers(answer, (200, {}))
                self.assertEqual((status, repeats, waits), (answer[0], 0, []))


class NamedAnswerTest(unittest.TestCase):
    def test_a_refusal_and_a_request_that_is_stored_but_not_finished_are_answers_with_a_name(self):
        for status in (400, 409, 422, 503):
            with self.subTest(status=status):
                self.assertEqual(named_answer(status, {"error": "REMITTANCE_NOT_CONFIRMED"}), "REMITTANCE_NOT_CONFIRMED")

    def test_an_answer_without_a_name_or_of_another_status_is_unexpected(self):
        for status, reply in ((503, "upstream request timeout"), (503, {}), (500, {"error": "INTERNAL"}), (404, {"error": "NOT_FOUND"}), (None, None)):
            with self.subTest(status=status, reply=reply):
                self.assertIsNone(named_answer(status, reply))



class StaffDeskTest(unittest.TestCase):
    def test_a_settlement_path_goes_to_the_settlement_site(self):
        for path in ("/payment/settlement/payouts?status=NEEDS_REVIEW", "/payment/settlement/merchant-reconciliation", "/payment/settlement/payouts/7/ask-again"):
            self.assertEqual(staff_desk(path), "settlement", path)

    def test_every_other_path_goes_to_the_admin_console(self):
        for path in ("/payment/payment/reviews", "/money/money/approvals", "/remittance/remittance/reviews/7/close-as-not-paid", "/payment/merchants/3"):
            self.assertEqual(staff_desk(path), "admin", path)


class JoinTest(unittest.TestCase):
    def joined(self, kind, answers=None):
        answers = answers or {}
        traffic = Traffic.__new__(Traffic)
        traffic.joined, traffic.members, traffic.run_id, traffic.web, traffic.credential = 0, {}, "run", "http://web", generated_credential()
        traffic.rng = random.Random(1)
        calls = []

        class SignUp:
            def call(self, method, url, token, body):
                calls.append((method, url.removeprefix("http://web/api"), body))
                return 200, {"membershipId": "41"}

        def as_member(member, method, path, body=None):
            calls.append((method, path, body))
            return answers.get(path, (200, {}))

        def as_staff(method, path, body=None):
            calls.append((method, path, body))
            return 200, {"membershipId": "41", "corp": False}

        traffic.http, traffic.as_member, traffic.as_staff = SignUp(), as_member, as_staff
        access = "header." + base64.urlsafe_b64encode(json.dumps({"membership_id": "41"}).encode()).decode() + ".signature"
        with mock.patch("traffic.sign_in.sign_in", return_value=({"access_token": access}, None)):
            return traffic.join(kind), calls

    def test_a_merchant_registers_its_account_becomes_corporate_and_is_admitted_in_that_order(self):
        member, calls = self.joined("merchant_refused")

        self.assertEqual([(method, path) for method, path, _ in calls], [
            ("POST", "/membership/memberships"),
            ("POST", "/banking/banking/account/register"),
            ("GET", "/membership/memberships/41"),
            ("PUT", "/membership/memberships/41"),
            ("PUT", "/payment/merchants/41/admission"),
        ])
        self.assertTrue(calls[1][2]["bankAccountNumber"].endswith("-refused"))
        self.assertEqual(calls[4][2], {"businessNumber": business_number.of_member("41"), "representativeName": "Traffic Representative 41", "termsAccepted": True})
        self.assertEqual(member.membership_id, "41")

    def test_a_customer_registers_its_account_and_asks_for_no_admission(self):
        _, calls = self.joined("customer")

        self.assertEqual([(method, path) for method, path, _ in calls], [("POST", "/membership/memberships"), ("POST", "/banking/banking/account/register")])

    def test_an_admission_that_is_refused_stops_the_run_and_names_the_answer(self):
        with self.assertRaisesRegex(ConfigError, "admission.*BUSINESS_NUMBER_TAKEN"):
            self.joined("merchant", {"/payment/merchants/41/admission": (409, {"error": "BUSINESS_NUMBER_TAKEN"})})

    def test_a_merchant_without_an_account_becomes_corporate_and_asks_for_no_admission(self):
        _, calls = self.joined("merchant_without_account")

        self.assertEqual([(method, path) for method, path, _ in calls], [
            ("POST", "/membership/memberships"),
            ("GET", "/membership/memberships/41"),
            ("PUT", "/membership/memberships/41"),
        ])
        self.assertEqual(EXPLAINS["pay_merchant_without_account"], {})
        self.assertIn("pay_merchant_without_account", SCENARIOS)


class PagesTest(unittest.TestCase):
    def test_reads_every_page_of_a_queue(self):
        traffic = Traffic.__new__(Traffic)
        base = "/remittance/remittance/reviews?size=200"
        pages = {
            base: {"reviews": [{"remittanceId": "a"}], "nextAfter": "7.a", "total": 2},
            f"{base}&after=7.a": {"reviews": [{"remittanceId": "b"}], "nextAfter": None, "total": 2},
        }
        traffic.listed = pages.__getitem__

        self.assertEqual([row["remittanceId"] for row in traffic.every("/remittance/remittance/reviews", "reviews", "after")], ["a", "b"])

class PayoutsTest(unittest.TestCase):
    def test_reads_every_page_of_the_payouts_of_a_status(self):
        traffic = Traffic.__new__(Traffic)
        base = "/payment/settlement/payouts?status=NEEDS_REVIEW&size=200"
        pages = {
            base: {"payouts": [{"payoutId": 9}, {"payoutId": 8}], "nextBefore": 8},
            f"{base}&before=8": {"payouts": [{"payoutId": 7}], "nextBefore": None},
        }
        asked = []
        traffic.listed = lambda path: asked.append(path) or pages[path]

        self.assertEqual([row["payoutId"] for row in traffic.payouts("NEEDS_REVIEW")], [9, 8, 7])
        self.assertEqual(asked, [base, f"{base}&before=8"])

    def test_reads_the_page_after_a_batch_from_its_mark(self):
        traffic = Traffic.__new__(Traffic)
        base = "/payment/settlement/payouts?status=UNCONFIRMED&size=200"
        pages = {
            base: {"payouts": [{"payoutId": None, "requestId": "payout-batch-9"}], "nextBefore": "batch-019f0000-0000-7000-8000-000000000009"},
            f"{base}&before=batch-019f0000-0000-7000-8000-000000000009": {"payouts": [{"payoutId": 7}], "nextBefore": None},
        }
        traffic.listed = pages.__getitem__

        self.assertEqual([row["payoutId"] for row in traffic.payouts("UNCONFIRMED")], [None, 7])

    def test_the_operator_asks_again_about_a_payout_of_the_old_sender_and_never_about_a_batch(self):
        traffic = Traffic.__new__(Traffic)
        traffic.members = ["9"]
        listed = {
            "UNCONFIRMED": [{"payoutId": None, "requestId": "payout-batch-9", "merchantId": "9"}, {"payoutId": 7, "merchantId": "9"}],
        }
        traffic.payouts = lambda status: listed.get(status, [])
        traffic.reason = lambda what: {"reason": what}
        asked = []
        traffic.as_staff = lambda method, path, body=None: asked.append(path) or (200, {})

        operator_asks_payout_again(traffic)

        self.assertEqual(asked, ["/payment/settlement/payouts/7/ask-again"])

    def test_a_page_it_could_not_read_ends_the_rows(self):
        traffic = Traffic.__new__(Traffic)
        traffic.listed = lambda path: None

        self.assertEqual(traffic.payouts("PAID"), [])


class LedgerReadTest(unittest.TestCase):
    def test_compose_is_asked_with_the_proof_of_the_gateway_and_no_longer_by_a_bare_name(self):
        import traffic
        args = traffic.arguments([])
        self.assertEqual(args.compose_project, "jaypay")
        reader = traffic.Traffic.__new__(traffic.Traffic)
        reader.money_url, reader.compose_project = None, "jaypay"
        done = mock.Mock(stdout='{"difference":0}\n200')
        with mock.patch("traffic.subprocess.run", return_value=done) as run:
            self.assertEqual(reader.internal("/ledger/reconciliation"), (200, {"difference": 0}))
        command = run.call_args.args[0]
        self.assertIn("X-JayPay-Service-Token: {{proof}}", command)
        self.assertIn("src=jaypay_identity-gateway", command[command.index("--mount") + 1].split(","))
        self.assertEqual(command[-2:], ["--url", "http://money-service:8080/ledger/reconciliation"])

    def test_the_modes_of_before_are_gone(self):
        import contextlib
        import io
        import traffic
        for words in (["--compose-identity"], ["--compose-network", "other_default"]):
            with self.subTest(words=words), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as refused:
                traffic.arguments(words)
            self.assertEqual(refused.exception.code, 2)

    def test_without_a_project_and_without_an_address_nothing_is_asked(self):
        import traffic
        reader = traffic.Traffic.__new__(traffic.Traffic)
        reader.money_url, reader.compose_project = None, ""
        status, said = reader.internal("/ledger/reconciliation")
        self.assertEqual(status, 0)
        self.assertIn("--compose-project", said)


if __name__ == "__main__":
    unittest.main()
