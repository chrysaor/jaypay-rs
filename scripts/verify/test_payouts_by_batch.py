#!/usr/bin/env python3
import unittest

import payouts_by_batch

EVERY = {
    "money-service": {},
    "banking-service": {"SERVICE_REMITTANCE_URL": "http://remittance-service:8080"},
    "payment-service": {},
    "remittance-service": {},
}


def environments(identity="proven", without=()):
    found = {service: {"SERVICE_IDENTITY": identity, **values} for service, values in EVERY.items()}
    for service, name in without:
        del found[service][name]
    return found


def deployment(name, values):
    return {"kind": "Deployment", "metadata": {"name": name},
            "spec": {"template": {"spec": {"containers": [
                {"name": name, "env": [{"name": key, "value": value} for key, value in values.items()]}]}}}}


class Problems(unittest.TestCase):
    def problems(self, found):
        return payouts_by_batch.problems("local", found)

    def assert_one(self, found, *words):
        problems = self.problems(found)
        self.assertEqual(len(problems), 1, problems)
        for word in words:
            self.assertIn(word, problems[0])

    def test_the_four_services_that_prove_their_names_are_no_problem(self):
        self.assertEqual(self.problems(environments()), [])

    def test_an_environment_without_the_services_is_no_problem(self):
        self.assertEqual(self.problems({}), [])

    def test_each_service_that_takes_declared_names_is_a_problem(self):
        problems = self.problems(environments(identity="declared"))
        self.assertEqual(len(problems), 4, problems)
        for service, problem in zip(sorted(EVERY), problems):
            self.assertIn(f"local/{service}", problem)
            self.assertIn("SERVICE_IDENTITY is declared", problem)
            self.assertIn("403", problem)

    def test_one_service_that_takes_declared_names_is_a_problem_of_that_service(self):
        for service in EVERY:
            with self.subTest(service=service):
                found = environments()
                found[service]["SERVICE_IDENTITY"] = "declared"
                self.assert_one(found, f"local/{service}", "SERVICE_IDENTITY is declared")

    def test_a_service_without_a_way_to_name_itself_is_a_problem(self):
        self.assert_one(environments(without=[("money-service", "SERVICE_IDENTITY")]),
                        "local/money-service", "SERVICE_IDENTITY is not set")

    def test_banking_service_without_the_address_of_the_remittances_is_a_problem(self):
        self.assert_one(environments(without=[("banking-service", "SERVICE_REMITTANCE_URL")]),
                        "local/banking-service", "SERVICE_REMITTANCE_URL", "refuses to start")

    def test_payment_service_without_any_one_of_the_services_that_pay_is_a_problem(self):
        for service in ("money-service", "banking-service", "remittance-service"):
            with self.subTest(service=service):
                found = environments()
                del found[service]
                self.assert_one(found, "local/payment-service", service, "no merchant is paid")

    def test_payment_service_alone_is_a_problem(self):
        self.assert_one({"payment-service": {"SERVICE_IDENTITY": "proven"}}, "local/payment-service",
                        "money-service and banking-service and remittance-service", "no merchant is paid")

    def test_the_other_services_without_payment_service_are_no_problem(self):
        found = environments()
        del found["payment-service"]
        self.assertEqual(self.problems(found), [])


class Read(unittest.TestCase):
    def test_the_values_of_the_deployments_are_read_by_the_name_of_the_service(self):
        manifests = [deployment(name, values) for name, values in environments().items()]
        manifests.append({"kind": "ConfigMap", "metadata": {"name": "banking-service"}})
        self.assertEqual(payouts_by_batch.of_manifests(manifests), environments())

    def test_a_value_from_a_secret_is_no_value_that_is_read(self):
        manifest = deployment("money-service", {})
        manifest["spec"]["template"]["spec"]["containers"][0]["env"] = [
            {"name": "DATABASE_PASSWORD", "valueFrom": {"secretKeyRef": {"key": "POSTGRES_PASSWORD"}}}]
        self.assertEqual(payouts_by_batch.of_manifests([manifest]), {"money-service": {}})

    def test_the_values_of_compose_are_read_by_the_name_of_the_service(self):
        services = {name: {"environment": values} for name, values in environments("declared").items()}
        services["postgres"] = {}
        self.assertEqual(payouts_by_batch.of_compose(services), environments("declared"))

    def test_compose_with_declared_names_is_a_problem_of_each_service(self):
        services = {name: {"environment": values} for name, values in environments("declared").items()}
        problems = payouts_by_batch.problems("compose.yaml", payouts_by_batch.of_compose(services))
        self.assertEqual(len(problems), 4, problems)


if __name__ == "__main__":
    unittest.main()
