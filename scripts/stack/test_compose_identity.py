import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from compose_identity import configure, overlay


class ComposeIdentity(unittest.TestCase):
    def setUp(self):
        self.services = {
            "payment-service": {"environment": {"SERVICE_MONEY_URL": "http://money-service:8080"}},
            "payment-service-jobs": {"environment": {"SERVICE_MONEY_URL": "http://money-service:8080"}},
            "money-service": {"environment": {}},
            "gateway": {},
            "shop-server": {},
            "traffic-generator": {},
        }

    def test_least_privilege_and_local_only(self):
        self.services["money-service"]["environment"]["DATABASE_URL"] = "not-for-issuer"
        config, plan = overlay(self.services, {"money-service", "payment-service"})
        self.assertEqual(config["name"], "jaypay-proven")
        self.assertNotIn("not-for-issuer", json.dumps(config))
        services = config["services"]
        self.assertNotIn("shop-server", services)
        self.assertNotIn("traffic-generator", services)
        self.assertNotIn("ports", services["compose-identity"])
        self.assertEqual(plan["payment-service-jobs"], ["money-service"])
        self.assertEqual(plan["gateway"], ["money-service", "payment-service"])
        names = set()
        for name in plan:
            service = services[name]
            mount, = service["volumes"]
            self.assertTrue(mount["read_only"])
            self.assertNotIn(mount["source"], names)
            names.add(mount["source"])
            self.assertEqual(service["depends_on"]["compose-identity"]["condition"], "service_healthy")
            if name != "gateway":
                self.assertEqual(service["environment"]["SERVICE_IDENTITY"], "proven")
        self.assertNotIn("identity-state", names)

    def test_another_project_takes_its_own_name(self):
        config, _ = overlay(self.services, {"money-service", "payment-service"}, "jaypay-rehearsal")
        self.assertEqual(config["name"], "jaypay-rehearsal")

    def test_only_gateway_receives_the_opt_in_configuration(self):
        config, plan = overlay(self.services, {"money-service", "payment-service"})
        with TemporaryDirectory() as directory:
            root = Path(directory)
            configure(config, plan, b"routes", root)
            files = {key: (root / Path(ref["file"]).name).read_bytes()
                     for key, ref in config["configs"].items()}
            self.assertEqual(json.loads(files["identity-plan"]), plan)
            self.assertEqual(files["identity-routes"], b"routes")
            self.assertIn(b"extensionApis:\n  enableBackend: true\n  enableLua: true", files["identity-controller"])
            self.assertEqual({s for s, value in config["services"].items() if "configs" in value},
                             {"gateway", "compose-identity"})

    def test_wrong_destination_or_missing_callee_stops_generation(self):
        for url in ("http://unknown-service:8080", "http://localhost:8080", "", "http://gateway:8090"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                self.services["payment-service"]["environment"]["SERVICE_MONEY_URL"] = url
                overlay(self.services, {"money-service", "payment-service"})
