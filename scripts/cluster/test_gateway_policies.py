import unittest

import gateway_policies


def policy(status, message="ok", conditions=None):
    return {
        "kind": "EnvoyExtensionPolicy",
        "metadata": {"namespace": "local", "name": "gateway-service-token"},
        "status": {"ancestors": [{"conditions": conditions or [{"type": "Accepted", "status": status, "message": message}]}]},
    }


class RefusedTest(unittest.TestCase):
    def test_an_accepted_policy_is_not_listed(self):
        self.assertEqual(gateway_policies.refused({"items": [policy("True")]}), [])

    def test_a_policy_the_gateway_skips_is_listed_with_its_message(self):
        found = gateway_policies.refused({"items": [policy("False", "Lua: Skipping Lua EnvoyExtensionPolicy as feature is disabled in the Gateway.")]})
        self.assertEqual(found, ["EnvoyExtensionPolicy local/gateway-service-token: Lua: Skipping Lua EnvoyExtensionPolicy as feature is disabled in the Gateway."])

    def test_a_condition_that_is_not_about_acceptance_is_not_listed(self):
        merged = [{"type": "Accepted", "status": "True"}, {"type": "Overridden", "status": "False", "message": "no"}]
        self.assertEqual(gateway_policies.refused({"items": [policy("True", conditions=merged)]}), [])

    def test_a_policy_without_a_status_is_not_listed(self):
        self.assertEqual(gateway_policies.refused({"items": [{"kind": "SecurityPolicy", "metadata": {"namespace": "local", "name": "x"}}]}), [])


if __name__ == "__main__":
    unittest.main()
