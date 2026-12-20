import unittest

import payout_handover


class Stack:
    def __init__(self, authority, activations=(), pause=(200, {"cutoverId": "c-1", "stops": []})):
        self.state = authority
        self.activations = list(activations)
        self.paused = pause
        self.calls = []

    def grant(self):
        self.calls.append("grant")

    def revoke(self):
        self.calls.append("revoke")

    def authority(self):
        self.calls.append("authority")
        return {"authority": self.state}

    def pause(self):
        self.calls.append("pause")
        if self.paused[0] == 200:
            self.state = "CUTOVER"
        return self.paused

    def activate(self):
        self.calls.append("activate")
        status, answer = self.activations.pop(0)
        if status == 200:
            self.state = "MONEY"
        return status, answer


ACTIVATED = (200, {"activationRevision": 7})
NOT_ANSWERED = (503, {"error": "HANDOVER_NOT_ANSWERED", "step": "RECONCILIATION"})
REFUSED = (409, {"error": "HANDOVER_REFUSED", "step": "ACTIVATION", "answeredError": "HANDOVER_NOT_COVERED"})


def run(stack):
    said = []
    waits = []
    try:
        now = payout_handover.hand_over(stack, wait=waits.append, say=said.append)
    except SystemExit as stopped:
        return None, str(stopped.code), waits
    return now, " ".join(said), waits


class PayoutHandoverTest(unittest.TestCase):
    def test_a_legacy_authority_is_paused_then_activated_and_the_role_is_taken_back(self):
        stack = Stack("LEGACY", [ACTIVATED])
        now, said, _ = run(stack)
        self.assertEqual(now, {"authority": "MONEY"})
        self.assertEqual(stack.calls, ["grant", "authority", "pause", "activate", "authority", "revoke"])
        self.assertIn("revision 7", said)

    def test_a_paused_authority_is_not_paused_again(self):
        stack = Stack("CUTOVER", [ACTIVATED])
        run(stack)
        self.assertEqual(stack.calls, ["grant", "authority", "activate", "authority", "revoke"])

    def test_an_authority_money_holds_is_left_alone(self):
        stack = Stack("MONEY")
        now, said, _ = run(stack)
        self.assertEqual(now, {"authority": "MONEY"})
        self.assertEqual(stack.calls, ["grant", "authority", "revoke"])
        self.assertIn("already", said)

    def test_an_activation_without_an_answer_is_sent_again_after_a_wait(self):
        stack = Stack("LEGACY", [NOT_ANSWERED, NOT_ANSWERED, ACTIVATED])
        now, _, waits = run(stack)
        self.assertEqual(now, {"authority": "MONEY"})
        self.assertEqual(stack.calls.count("activate"), 3)
        self.assertEqual(waits, [payout_handover.ACTIVATION_WAIT_SECONDS] * 2)

    def test_a_refused_activation_stops_with_what_money_answered_and_the_role_is_taken_back(self):
        stack = Stack("LEGACY", [REFUSED])
        now, failure, _ = run(stack)
        self.assertIsNone(now)
        self.assertIn("HANDOVER_NOT_COVERED", failure)
        self.assertIn("stays paused", failure)
        self.assertEqual(stack.calls[-1], "revoke")

    def test_an_activation_that_never_answers_gives_up_and_the_role_is_taken_back(self):
        stack = Stack("LEGACY", [NOT_ANSWERED] * payout_handover.ACTIVATION_ATTEMPTS)
        now, failure, waits = run(stack)
        self.assertIsNone(now)
        self.assertIn("run make payout-handover again", failure)
        self.assertEqual(len(waits), payout_handover.ACTIVATION_ATTEMPTS - 1)
        self.assertEqual(stack.calls[-1], "revoke")

    def test_a_refused_pause_stops_before_any_activation(self):
        stack = Stack("LEGACY", pause=(400, {"error": "INVALID_HANDOVER"}))
        now, failure, _ = run(stack)
        self.assertIsNone(now)
        self.assertIn("INVALID_HANDOVER", failure)
        self.assertNotIn("activate", stack.calls)
        self.assertEqual(stack.calls[-1], "revoke")


class Signed(payout_handover.Stack):
    def __init__(self, answers):
        super().__init__("http://site", "http://keycloak", "manager", "generated", "generated")
        self.answers = list(answers)
        self.bearers = []
        self.issued = 0

    def realm_token(self):
        self.issued += 1
        return f"realm-{self.issued}"

    def site_token(self):
        self.issued += 1
        return f"site-{self.issued}"

    def send(self, method, url, body=None, token=None, form=None):
        self.bearers.append(token)
        return self.answers.pop(0)


class ExpiredSignInTest(unittest.TestCase):
    def test_a_request_of_the_handover_refused_as_not_signed_in_is_sent_again_with_a_new_sign_in(self):
        stack = Signed([(200, "{}"), (401, ""), (200, '{"authority": "MONEY"}')])
        stack.as_admin("GET", "")
        self.assertEqual(stack.as_admin("GET", ""), (200, {"authority": "MONEY"}))
        self.assertEqual(stack.bearers, ["site-1", "site-1", "site-2"])

    def test_the_role_is_taken_back_with_a_new_sign_in_of_the_realm(self):
        stack = Signed([(409, "{}"), (200, '{"name": "settlement-admin"}'), (200, '[{"id": "u-1"}]'), (204, "")] * 2)
        stack.grant()
        stack.revoke()
        self.assertEqual(stack.bearers, ["realm-1"] * 4 + ["realm-2"] * 4)

    def test_a_call_to_the_realm_refused_as_not_signed_in_is_sent_again_with_a_new_sign_in(self):
        stack = Signed([(401, ""), (200, "[]")])
        self.assertEqual(stack.realm("GET", "/users"), (200, []))
        self.assertEqual(stack.bearers, ["realm-1", "realm-2"])


if __name__ == "__main__":
    unittest.main()
