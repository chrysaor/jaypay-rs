#!/usr/bin/env python3
import unittest

import payout_switches

EVERY = {
    "money-service": {"MONEY_PAYOUT_DISPATCH_GRANTS": "true", "PAYOUT_DECIDING_ROUNDS": "true"},
    "banking-service": {
        "BANKING_PAYOUT_ACCOUNTS": "true", "BANKING_PREPARE_PAYOUTS": "true", "BANKING_SIMULATE_PAYOUTS": "true",
        "BANKING_DELIVER_PAYOUT_EVIDENCE": "true", "SERVICE_REMITTANCE_URL": "http://remittance-service:8080"},
    "payment-service": {},
    "remittance-service": {"REMITTANCE_TRANSFER_PROOFS": "true"},
}


def environments(identity="proven", without=(), **changed):
    found = {service: {"SERVICE_IDENTITY": identity, **values} for service, values in EVERY.items()}
    for service, name in without:
        del found[service][name]
    for name, value in changed.items():
        for values in found.values():
            if name in values:
                values[name] = value
    return found


def deployment(name, values):
    return {"kind": "Deployment", "metadata": {"name": name},
            "spec": {"template": {"spec": {"containers": [
                {"name": name, "env": [{"name": key, "value": value} for key, value in values.items()]}]}}}}


class Problems(unittest.TestCase):
    def problems(self, found):
        return payout_switches.problems("local", found)

    def assert_one(self, found, *words):
        problems = self.problems(found)
        self.assertEqual(len(problems), 1, problems)
        for word in words:
            self.assertIn(word, problems[0])

    def test_every_switch_on_where_the_callers_are_proven_is_no_problem(self):
        self.assertEqual(self.problems(environments()), [])

    def test_no_switch_where_the_callers_are_declared_is_no_problem_without_payment_service(self):
        others = [service for service in EVERY if service != "payment-service"]
        self.assertEqual(self.problems({service: {"SERVICE_IDENTITY": "declared"} for service in others}), [])

    def test_every_switch_set_to_false_is_no_problem_without_payment_service(self):
        off = {service: {"SERVICE_IDENTITY": "declared", **{name: "false" for name in values if name.isupper() and "URL" not in name}}
               for service, values in EVERY.items() if service != "payment-service"}
        self.assertEqual(self.problems(off), [])

    def test_payment_service_beside_services_with_every_switch_off_is_a_problem_because_it_pays_by_batch_only(self):
        off = {service: {"SERVICE_IDENTITY": "proven", **{name: "false" for name in values if name.isupper() and "URL" not in name}}
               for service, values in EVERY.items()}
        self.assert_one(off, "local/payment-service", "has no switch", "MONEY_PAYOUT_DISPATCH_GRANTS of money-service",
                        "PAYOUT_DECIDING_ROUNDS of money-service", "BANKING_PAYOUT_ACCOUNTS of banking-service",
                        "BANKING_PREPARE_PAYOUTS of banking-service", "BANKING_SIMULATE_PAYOUTS of banking-service",
                        "BANKING_DELIVER_PAYOUT_EVIDENCE of banking-service", "no merchant is paid")

    def test_payment_service_alone_is_a_problem(self):
        self.assert_one({"payment-service": {"SERVICE_IDENTITY": "proven"}}, "local/payment-service", "no merchant is paid")

    def test_an_environment_without_the_services_is_no_problem(self):
        self.assertEqual(self.problems({}), [])

    def test_a_switch_that_is_neither_true_nor_false_is_a_problem(self):
        found = environments(PAYOUT_DECIDING_ROUNDS="yes")
        del found["payment-service"]
        self.assert_one(found, "local/money-service", "PAYOUT_DECIDING_ROUNDS is yes", "refuses to start")

    def test_the_simulated_bank_without_the_preparation_is_a_problem(self):
        found = environments(BANKING_PREPARE_PAYOUTS="false")
        del found["payment-service"]
        self.assert_one(found, "local/banking-service", "BANKING_SIMULATE_PAYOUTS", "BANKING_PREPARE_PAYOUTS")

    def test_the_preparation_without_the_payout_accounts_is_a_problem(self):
        found = environments(BANKING_PAYOUT_ACCOUNTS="false")
        del found["payment-service"]
        self.assert_one(found, "local/banking-service", "BANKING_PREPARE_PAYOUTS", "BANKING_PAYOUT_ACCOUNTS")

    def test_the_preparation_without_the_address_of_the_remittances_is_a_problem(self):
        self.assert_one(environments(without=[("banking-service", "SERVICE_REMITTANCE_URL")]),
                        "local/banking-service", "BANKING_PREPARE_PAYOUTS", "SERVICE_REMITTANCE_URL")

    def test_the_preparation_without_the_proofs_of_the_remittances_is_a_problem(self):
        self.assert_one(environments(REMITTANCE_TRANSFER_PROOFS="false"),
                        "local/banking-service", "BANKING_PREPARE_PAYOUTS", "REMITTANCE_TRANSFER_PROOFS of remittance-service",
                        "TRANSFERRING")

    def test_the_batches_without_any_one_of_what_they_need_are_a_problem(self):
        for service, name in (("money-service", "MONEY_PAYOUT_DISPATCH_GRANTS"), ("money-service", "PAYOUT_DECIDING_ROUNDS"),
                              ("banking-service", "BANKING_SIMULATE_PAYOUTS"),
                              ("banking-service", "BANKING_DELIVER_PAYOUT_EVIDENCE")):
            with self.subTest(name=name):
                self.assert_one(environments(without=[(service, name)]), "local/payment-service", "has no switch",
                                f"{name} of {service}")

    def test_the_batches_without_the_preparation_at_the_bank_are_a_problem(self):
        found = environments(BANKING_PREPARE_PAYOUTS="false", BANKING_SIMULATE_PAYOUTS="false")
        self.assert_one(found, "local/payment-service", "has no switch", "BANKING_PREPARE_PAYOUTS of banking-service")

    def test_a_switch_on_where_the_service_takes_declared_names_is_a_problem(self):
        problems = self.problems(environments(identity="declared"))
        self.assertEqual(len(problems), 4, problems)
        for service, problem in zip(sorted(EVERY), problems):
            self.assertIn(f"local/{service}", problem)
            self.assertIn("SERVICE_IDENTITY is declared", problem)
            self.assertIn("403", problem)

    def test_a_switch_on_a_service_that_another_calls_by_a_declared_name_is_a_problem(self):
        found = environments()
        found["payment-service"]["SERVICE_IDENTITY"] = "declared"
        self.assert_one(found, "local/payment-service", "SERVICE_IDENTITY is declared", "has no switch")

    def test_a_missing_service_whose_switch_is_needed_is_a_problem(self):
        found = environments()
        del found["remittance-service"]
        self.assert_one(found, "local/banking-service", "REMITTANCE_TRANSFER_PROOFS of remittance-service")


class Read(unittest.TestCase):
    def test_the_values_of_the_deployments_are_read_by_the_name_of_the_service(self):
        manifests = [deployment(name, values) for name, values in environments().items()]
        manifests.append({"kind": "ConfigMap", "metadata": {"name": "banking-service"}})
        self.assertEqual(payout_switches.of_manifests(manifests), environments())

    def test_a_value_from_a_secret_is_no_value_of_a_switch(self):
        manifest = deployment("money-service", {})
        manifest["spec"]["template"]["spec"]["containers"][0]["env"] = [
            {"name": "DATABASE_PASSWORD", "valueFrom": {"secretKeyRef": {"key": "POSTGRES_PASSWORD"}}}]
        self.assertEqual(payout_switches.of_manifests([manifest]), {"money-service": {}})

    def test_the_values_of_compose_are_read_by_the_name_of_the_service(self):
        services = {name: {"environment": values} for name, values in environments("declared").items()}
        services["postgres"] = {}
        self.assertEqual(payout_switches.of_compose(services), environments("declared"))

    def test_compose_with_a_switch_on_and_declared_names_is_a_problem(self):
        services = {name: {"environment": values} for name, values in environments("declared").items()}
        problems = payout_switches.problems("compose.yaml", payout_switches.of_compose(services))
        self.assertEqual(len(problems), 4, problems)


if __name__ == "__main__":
    unittest.main()
