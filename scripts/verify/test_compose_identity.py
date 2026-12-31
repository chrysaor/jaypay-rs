import json
import unittest

import compose_identity


def credentials(name):
    return {"type": "volume", "source": f"identity-{name}", "target": "/var/run/jaypay", "read_only": True,
            "volume": {"nocopy": True}}


def workload(name, mode="proven", **destinations):
    return {
        "environment": {"SERVICE_IDENTITY": mode,
                        **{f"SERVICE_{key}_URL": f"http://{value}:8080" for key, value in destinations.items()}},
        "depends_on": {"compose-identity": {"condition": "service_healthy"}},
        "volumes": [credentials(name)],
    }


def stack():
    services = {
        "payment-service": workload("payment-service", MONEY="money-service"),
        "payment-service-jobs": workload("payment-service-jobs", MONEY="money-service"),
        "money-service": workload("money-service"),
        "traffic-generator": workload("traffic-generator"),
        "shop-server": {"environment": {"SERVICE_IDENTITY": "declared"}},
        "postgres": {"environment": {}},
        "gateway": {"depends_on": {"compose-identity": {"condition": "service_healthy"}},
                    "volumes": [{"type": "volume", "source": "gateway-state", "target": "/home/nonroot"},
                                credentials("gateway")]},
    }
    plan = compose_identity.plan(services)
    services["compose-identity"] = {
        "configs": [{"source": "identity-plan", "target": "/run/jaypay/plan.json"}],
        "volumes": [{"type": "volume", "source": "identity-state", "target": "/run/jaypay/state"},
                    *({"type": "volume", "source": f"identity-{name}", "target": f"/run/jaypay/{name}"} for name in plan)],
    }
    local = {name: "proven" for name in services if name not in ("shop-server", "postgres", "gateway", "compose-identity")}
    local["shop-server"] = "declared"
    return services, plan, local


ISSUER = 'fn known_service(service: &str) -> bool {\n    matches!(service, "money-service" | "payment-service" | "traffic-generator")\n}\n'


class ComposeIdentity(unittest.TestCase):
    def problems(self, change=lambda services, plan, local: None, issuer=ISSUER):
        services, plan, local = stack()
        change(services, plan, local)
        return compose_identity.problems(services, plan, local, issuer)

    def test_the_stack_as_it_is_has_no_problem(self):
        self.assertEqual(self.problems(), [])

    def test_the_plan_names_what_each_workload_calls_and_every_service_for_the_gateway(self):
        _, plan, _ = stack()
        self.assertEqual(plan, {
            "gateway": ["money-service", "payment-service"],
            "money-service": [],
            "payment-service": ["money-service"],
            "payment-service-jobs": ["money-service"],
            "traffic-generator": [],
        })

    def test_a_service_that_takes_a_declared_name_again_is_a_problem(self):
        for name in ("money-service", "payment-service-jobs"):
            with self.subTest(name=name):
                def declared(services, plan, local, name=name):
                    services[name]["environment"]["SERVICE_IDENTITY"] = "declared"
                    local[name] = "declared"
                found = self.problems(declared)
                self.assertIn(f"{name}: SERVICE_IDENTITY is declared in compose.yaml, and a service of the default Compose stack takes no name without its proof", found)

    def test_compose_and_the_local_cluster_name_the_same_mode(self):
        def differ(services, plan, local):
            services["traffic-generator"]["environment"]["SERVICE_IDENTITY"] = "declared"
        self.assertIn("traffic-generator: SERVICE_IDENTITY is declared in compose.yaml and proven in deploy/envs/local", self.problems(differ))

        def unset(services, plan, local):
            del services["shop-server"]["environment"]["SERVICE_IDENTITY"]
        self.assertIn("shop-server: SERVICE_IDENTITY is not set in compose.yaml and declared in deploy/envs/local", self.problems(unset))

    def test_a_plan_that_differs_from_the_destinations_is_a_problem(self):
        def another_destination(services, plan, local):
            services["money-service"]["environment"]["SERVICE_PAYMENT_URL"] = "http://payment-service:8080"
        found = self.problems(another_destination)
        self.assertEqual(len(found), 1)
        self.assertIn("infra/docker/compose-identity/plan.json", found[0])
        self.assertIn('"money-service": ["payment-service"]', found[0])

        def new_service(services, plan, local):
            services["wallet-service"] = workload("wallet-service")
            local["wallet-service"] = "proven"
        found = self.problems(new_service)
        self.assertTrue(any("plan.json" in problem for problem in found))
        self.assertIn("wallet-service: backend/libs/compose-identity/src/main.rs does not know it, so the issuer refuses the plan", found)

    def test_a_destination_that_is_no_service_of_the_stack_is_a_problem(self):
        for url in ("http://unknown-service:8080", "http://localhost:8080", "", "http://gateway:8090", "http://money-service:8080/"):
            with self.subTest(url=url):
                def elsewhere(services, plan, local, url=url):
                    services["payment-service"]["environment"]["SERVICE_MONEY_URL"] = url
                self.assertIn(f"payment-service: SERVICE_MONEY_URL is {url or 'empty'}, not http://<a service of compose.yaml>:8080", self.problems(elsewhere))

    def test_a_workload_reads_only_its_own_credentials_and_waits_for_the_issuer(self):
        def of_another(services, plan, local):
            services["payment-service"]["volumes"] = [dict(credentials("money-service"))]
        self.assertIn("payment-service: mounts identity-money-service, the credentials of another workload", self.problems(of_another))

        def writable(services, plan, local):
            services["money-service"]["volumes"][0]["read_only"] = False
        self.assertIn("money-service: must mount identity-money-service at /var/run/jaypay, read-only and without a copy of the image", self.problems(writable))

        def missing(services, plan, local):
            services["gateway"]["volumes"].pop()
        self.assertIn("gateway: must mount identity-gateway at /var/run/jaypay, read-only and without a copy of the image", self.problems(missing))

        def authority(services, plan, local):
            services["shop-server"]["volumes"] = [{"type": "volume", "source": "identity-state", "target": "/state"}]
        self.assertIn("shop-server: mounts identity-state, the credentials of another workload", self.problems(authority))

        def early(services, plan, local):
            services["payment-service-jobs"]["depends_on"]["compose-identity"]["condition"] = "service_started"
        self.assertIn("payment-service-jobs: must start after compose-identity is healthy", self.problems(early))

    def test_the_issuer_writes_every_volume_of_the_plan_and_publishes_nothing(self):
        def unwritten(services, plan, local):
            services["compose-identity"]["volumes"] = [volume for volume in services["compose-identity"]["volumes"] if volume["source"] != "identity-gateway"]
        self.assertIn("compose-identity: must mount identity-gateway at /run/jaypay/gateway", self.problems(unwritten))

        def published(services, plan, local):
            services["compose-identity"]["ports"] = [{"published": "443", "target": 443}]
        self.assertIn("compose-identity: publishes a port, and the issuer answers only inside the Compose network", self.problems(published))

        def without_plan(services, plan, local):
            services["compose-identity"]["configs"] = []
        self.assertIn("compose-identity: must read the plan at /run/jaypay/plan.json", self.problems(without_plan))

        def gone(services, plan, local):
            del services["compose-identity"]
        self.assertIn("compose.yaml runs no compose-identity, so no workload gets a token", self.problems(gone))

    def test_the_names_the_issuer_knows_are_read_from_its_source(self):
        source = 'fn known_service(service: &str) -> bool {\n    matches!(\n        service,\n        "banking-service"\n            | "money-service"\n    )\n}\n'
        source += 'fn known_workload(name: &str) -> bool {\n    name == "traffic-generator" || known_service(name.strip_suffix("-jobs").unwrap_or(name))\n}\n'
        self.assertEqual(compose_identity.known(source), {"banking-service", "money-service", "traffic-generator"})
        self.assertEqual(json.loads(compose_identity.written(stack()[1])), stack()[1])


if __name__ == "__main__":
    unittest.main()
