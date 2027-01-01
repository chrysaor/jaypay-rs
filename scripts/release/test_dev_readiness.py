from copy import deepcopy
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import dev_readiness


def selector(name):
    return {"app.kubernetes.io/name": name}


def stateful(name, port, args):
    container = {"name": name, "args": args, "ports": [{"name": "http", "containerPort": port}]}
    template = {"metadata": {"labels": selector(name)}, "spec": {"containers": [container]}}
    claim = {"metadata": {"name": "data", "labels": {"jaypay.io/environment": "dev"}}}
    return {"kind": "StatefulSet", "metadata": {"name": name},
            "spec": {"serviceName": name, "template": template, "volumeClaimTemplates": [claim]}}


class DevReadinessTest(unittest.TestCase):
    def setUp(self):
        self.targets = {"targets": ["alertmanager:9093"]}
        self.config = {
            "global": {"external_labels": {"environment": "dev"}},
            "alerting": {"alertmanagers": [{"static_configs": [self.targets]}]},
            "scrape_configs": [
                {"job_name": "jaypay", "static_configs": [
                    {"targets": ["wallet-service.dev.svc.cluster.local:9080"], "labels": {"namespace": "dev"}}]},
                {"job_name": "alertmanager", "static_configs": [deepcopy(self.targets)]},
            ],
        }
        config_map = {"kind": "ConfigMap", "metadata": {"name": "prometheus-files"},
                      "data": {"prometheus.yml": self.config}}
        self.args = ["--config.file=/etc/prometheus/prometheus.yml", "--storage.tsdb.path=/prometheus",
                     "--storage.tsdb.retention.time=7d"]
        self.prometheus = stateful("prometheus", 9090, self.args)
        self.receiver = stateful("alertmanager", 9093, ["--config.file=/tmp/alertmanager/alertmanager.yml"])
        receiver = self.receiver["spec"]["template"]["spec"]
        self.alertmanager = receiver["containers"][0]
        self.alertmanager["env"] = [{"name": "GRAFANA_URL", "value": "https://grafana.invalid"}]
        self.alertmanager["volumeMounts"] = [{"name": "scratch", "mountPath": "/tmp"}]
        receiver["volumes"] = [{"name": "scratch", "emptyDir": {}}]
        self.service = {"kind": "Service", "metadata": {"name": "alertmanager"},
                        "spec": {"selector": selector("alertmanager"),
                                 "ports": [{"name": "http", "port": 9093, "targetPort": "http"}]}}
        self.peers = [{"podSelector": {"matchLabels": selector(name)}} for name in ("grafana", "prometheus")]
        self.ingress = {"from": self.peers, "ports": [{"port": "http"}]}
        self.policy = {"kind": "NetworkPolicy", "metadata": {"name": "alertmanager"},
                       "spec": {"podSelector": {"matchLabels": selector("alertmanager")},
                                "policyTypes": ["Ingress"], "ingress": [self.ingress]}}
        self.objects = [config_map, self.prometheus, self.receiver, self.service, self.policy]

    def rejected(self):
        with self.assertRaises(ValueError):
            dev_readiness.check_platform(self.objects)

    def test_repeat_checks_leave_the_objects_unchanged(self):
        original = deepcopy(self.objects)
        for _ in range(2):
            dev_readiness.check_platform(self.objects)
            self.assertEqual(self.objects, original)

    def test_missing_service_or_ingress_rule(self):
        for item in (self.service, self.policy):
            with self.subTest(kind=item["kind"]):
                self.objects.remove(item)
                self.rejected()
                self.objects.append(item)

    def test_service_and_policy_must_select_the_receiver(self):
        for labels in (self.service["spec"]["selector"], self.policy["spec"]["podSelector"]["matchLabels"]):
            labels.update(selector("grafana"))
            self.rejected()
            labels.update(selector("alertmanager"))

    def test_ingress_must_allow_prometheus_in_its_own_namespace(self):
        self.peers.pop()
        self.rejected()
        self.peers.append({"podSelector": {"matchLabels": selector("prometheus")},
                           "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "prod"}}})
        self.rejected()

    def test_ingress_must_allow_the_named_receiver_port(self):
        self.ingress["ports"] = [{"port": "metrics"}]
        self.rejected()

    def test_misdirected_alerts_fail_even_if_the_scrape_target_is_right(self):
        self.targets["targets"] = ["alertmanager.prod.svc.cluster.local:9093"]
        self.rejected()

    def test_dev_does_not_keep_production_retention(self):
        self.args[-1] = "--storage.tsdb.retention.time=35d"
        self.rejected()

    def test_alerts_must_have_the_dev_environment(self):
        self.config["global"]["external_labels"]["environment"] = "prod"
        self.rejected()

    def test_a_production_claim_cannot_back_a_dev_workload(self):
        for workload in (self.prometheus, self.receiver):
            labels = workload["spec"]["volumeClaimTemplates"][0]["metadata"]["labels"]
            labels["jaypay.io/environment"] = "prod"
            self.rejected()
            labels["jaypay.io/environment"] = "dev"

    def test_dev_scrapes_cannot_include_another_environment(self):
        group = self.config["scrape_configs"][0]["static_configs"][0]
        group["targets"].append("wallet-service.prod.svc.cluster.local:9080")
        self.rejected()

    def test_the_service_port_must_reach_the_alertmanager_container(self):
        self.service["spec"]["ports"][0]["targetPort"] = "metrics"
        self.rejected()
        self.service["spec"]["ports"][0]["targetPort"] = "http"
        self.receiver["spec"]["template"]["spec"]["containers"][0]["ports"][0]["containerPort"] = 9090
        self.rejected()

    def test_a_receiver_cannot_be_duplicated_or_placed_outside_platform(self):
        self.objects.append(deepcopy(self.service))
        self.rejected()
        self.objects.pop()
        self.service["metadata"]["namespace"] = "prod"
        self.rejected()

    def test_receiver_needs_grafana_and_writable_scratch(self):
        self.alertmanager["volumeMounts"][0]["readOnly"] = True
        self.rejected()
        self.alertmanager["volumeMounts"][0]["readOnly"] = False
        self.alertmanager["env"].clear()
        self.rejected()


class EnvironmentRevision(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = directory.name
        self.git("init", "--quiet", "--initial-branch=main")
        self.git("commit", "--allow-empty", "-qm", "base")
        self.base = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", self.base)
        self.git("commit", "--allow-empty", "-qm", "proposal")
        self.proposal = self.git("rev-parse", "HEAD")
        self.git("tag", "-a", "proposal", "-m", "proposal")
        self.git("commit", "--allow-empty", "-qm", "another change")
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(self.repo)
        output = patch("dev_readiness.print")
        output.start()
        self.addCleanup(output.stop)

    def git(self, *args):
        return subprocess.check_output(["git", "-C", self.repo, "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                                        "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args], text=True).strip()

    def test_readiness_uses_the_proposed_commit_or_defaults_to_origin_main(self):
        with patch.dict(os.environ, PARITY_REPO=self.repo), patch.object(dev_readiness, "check") as check:
            os.environ.pop("PARITY_CANDIDATE", None)
            dev_readiness.main()
            self.assertEqual(check.call_args.args[3], self.base)
            os.environ["PARITY_CANDIDATE"] = self.proposal
            dev_readiness.main()
            self.assertEqual(check.call_args.args[3], self.proposal)

    def test_invalid_or_missing_commits_cannot_fall_back_to_main(self):
        for value in ("", "HEAD", self.proposal[:12], self.proposal.upper(), "0" * 40, self.git("rev-parse", "refs/tags/proposal")):
            with self.subTest(value=value), patch.dict(os.environ, PARITY_REPO=self.repo, PARITY_CANDIDATE=value):
                with patch.object(dev_readiness, "check") as check:
                    with self.assertRaises((ValueError, subprocess.CalledProcessError)):
                        dev_readiness.main()
                    check.assert_not_called()

    def test_local_replacement_cannot_change_the_requested_tree(self):
        self.git("replace", self.proposal, self.base)
        contents = dev_readiness.git(self.repo, "cat-file", "commit", self.proposal)
        self.assertIn(b"proposal\n", contents)
