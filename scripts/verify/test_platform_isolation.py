import importlib
import unittest

verify = importlib.import_module("check-deploy")


class PlatformIsolationTest(unittest.TestCase):
    def setUp(self):
        self.names = {"pay", "money"}
        self.job = {
            "job_name": "jaypay",
            "static_configs": [{"labels": {"namespace": "dev"},
                                "targets": ["pay.dev.svc.cluster.local:9080", "money.dev.svc.cluster.local:9080"]}],
        }

    def test_only_matching_targets_are_accepted(self):
        self.assertTrue(verify.scoped_targets(self.job, "dev", self.names))

    def test_a_label_cannot_hide_a_foreign_target(self):
        self.job["static_configs"][0]["targets"][0] = "pay.prod.svc.cluster.local:9080"
        self.assertFalse(verify.scoped_targets(self.job, "dev", self.names))

    def test_a_missing_namespace_label_is_not_allowed(self):
        self.job["static_configs"][0].pop("labels")
        self.assertFalse(verify.scoped_targets(self.job, "dev", self.names))

    def test_targets_of_a_different_environment_do_not_pass(self):
        self.assertFalse(verify.scoped_targets(self.job, "prod", self.names))

    def test_a_second_scrape_group_is_not_allowed(self):
        self.job["static_configs"].append({"labels": {"namespace": "prod"}, "targets": ["pay.prod.svc.cluster.local:9080"]})
        self.assertFalse(verify.scoped_targets(self.job, "dev", self.names))

    def test_a_second_discovery_method_is_not_allowed(self):
        self.job["dns_sd_configs"] = [{"names": ["pay.prod.svc.cluster.local"]}]
        self.assertFalse(verify.scoped_targets(self.job, "dev", self.names))

    def test_an_omission_and_a_duplicate_do_not_balance(self):
        self.job["static_configs"][0]["targets"][0] = "money.dev.svc.cluster.local:9080"
        self.assertFalse(verify.scoped_targets(self.job, "dev", self.names))
