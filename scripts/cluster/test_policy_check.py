import importlib.util
import os
import stat
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "verify"))

import network_policy

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(SCRIPTS))
spec = importlib.util.spec_from_file_location("policy_check", os.path.join(SCRIPTS, "policy-check.py"))
policy_check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(policy_check)

TARGET = "banking-service.jaypay.svc.cluster.local:8080"
TARGETS = {TARGET: ("banking-service", "http")}
ALLOWED = {("banking-service", "http", "frontend-web"), ("banking-service", "http", network_policy.GATEWAY)}
REQUIRED = {"frontend-web", network_policy.GATEWAY}


def tested(name, outcome="closed"):
    return (name, name, False, {TARGET: outcome})


def untested(name):
    return (name, name, False, None)


SITE_NAMESPACE = [{"kind": "Deployment", "metadata": {"name": "frontend-web"}}]
PLATFORM_NAMESPACE = [{"kind": "StatefulSet", "metadata": {"name": "otel-collector"}}]


def policy(*peers):
    return {"kind": "NetworkPolicy", "metadata": {"name": "otel-collector"}, "spec": {"ingress": [{"from": list(peers)}]}}


class RequiredCallersTest(unittest.TestCase):
    def test_the_probes_and_every_site_are_required(self):
        required = policy_check.required_callers(ROOT, SITE_NAMESPACE)

        self.assertLessEqual({"frontend-web", "frontend-admin", "frontend-partner", "frontend-settlement"}, required)
        self.assertLessEqual({policy_check.PROBE, policy_check.STRANGER}, required)

    def test_the_gateway_is_required(self):
        self.assertIn(network_policy.GATEWAY, policy_check.required_callers(ROOT, SITE_NAMESPACE))

    def test_a_namespace_without_a_site_requires_only_the_probes(self):
        self.assertEqual({policy_check.PROBE, policy_check.STRANGER}, policy_check.required_callers(ROOT, PLATFORM_NAMESPACE))


class OutsideCallersTest(unittest.TestCase):
    def test_only_inactive_application_namespaces_are_skipped(self):
        peers = [{"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": namespace}},
                  "podSelector": {"matchLabels": {network_policy.NAME: "money-service"}}}
                 for namespace in ("local", "dev", "prod")]
        gateway = {"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "envoy-gateway-system"}},
                   "podSelector": {"matchLabels": {network_policy.GATEWAY_POD_LABEL: "gateway"}}}
        manifests = [policy(*peers, gateway)]

        for active, inactive in (("dev", "local"), ("local", "dev")):
            callers = policy_check.outside_callers(manifests, [inactive, "prod"])
            self.assertEqual({f"{active}/money-service", network_policy.GATEWAY}, set(callers))

    def test_a_workload_of_another_namespace_is_named_with_its_namespace(self):
        peer = {"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "jaypay"}},
                "podSelector": {"matchLabels": {network_policy.NAME: "money-service"}}}

        self.assertEqual({"jaypay/money-service": ("jaypay", f"{network_policy.NAME}=money-service")}, policy_check.outside_callers([policy(peer)]))

    def test_a_job_is_a_one_shot_caller_and_a_deployment_is_not(self):
        def workload(kind, name):
            return {"kind": kind, "metadata": {"name": f"{name}-0123456789"},
                    "spec": {"template": {"metadata": {"labels": {network_policy.NAME: name}}}}}

        manifests = [workload("Job", "money-migrate"), workload("Deployment", "money-service")]

        self.assertEqual({"money-migrate"}, policy_check.one_shot_callers(manifests))

    def test_a_stand_in_of_a_one_shot_caller_carries_its_name_and_differs_from_the_probe(self):
        name = policy_check.stand_in_name("jaypay/money-migrate")
        pod = policy_check.probe_pod("jaypay", "money-migrate", "busybox", name)

        self.assertEqual("money-migrate", pod["metadata"]["labels"][network_policy.NAME])
        self.assertEqual("jaypay", pod["metadata"]["namespace"])
        self.assertNotEqual(policy_check.PROBE, pod["metadata"]["name"])

    def test_the_gateway_is_named_the_gateway(self):
        peer = {"namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "envoy-gateway-system"}},
                "podSelector": {"matchLabels": {network_policy.GATEWAY_POD_LABEL: "gateway"}}}

        self.assertEqual([network_policy.GATEWAY], list(policy_check.outside_callers([policy(peer)])))


class GuestContainerTest(unittest.TestCase):
    def test_a_guest_runs_the_connections_under_the_restricted_profile(self):
        patch = policy_check.guest_container("guest-1", "busybox:pinned", [TARGET])

        [guest] = patch["spec"]["ephemeralContainers"]
        self.assertEqual(("guest-1", "busybox:pinned"), (guest["name"], guest["image"]))
        self.assertEqual(["reach", TARGET], guest["command"][3:])
        context = guest["securityContext"]
        self.assertEqual((True, False, ["ALL"]), (context["runAsNonRoot"], context["allowPrivilegeEscalation"], context["capabilities"]["drop"]))
        self.assertEqual("RuntimeDefault", context["seccompProfile"]["type"])

    def test_the_outcome_of_a_guest_is_read_from_its_lines(self):
        self.assertEqual({TARGET: "open", "valkey:6379": "closed"}, policy_check.outcome_of(f"{TARGET} open\n\nvalkey:6379 closed\n"))
        self.assertIsNone(policy_check.outcome_of("untestable\n"))


class JudgeTest(unittest.TestCase):
    def test_every_required_caller_tested_and_matching_passes(self):
        results = [tested("frontend-web", "open"), tested(network_policy.GATEWAY, "open"), tested("money-service")]

        failures, opened, refused = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual([], failures)
        self.assertEqual((2, 1), (opened, refused))

    def test_an_optional_caller_without_a_shell_is_skipped(self):
        results = [tested("frontend-web", "open"), tested(network_policy.GATEWAY, "open"), untested("money-service")]

        failures, _, _ = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual([], failures)

    def test_a_required_caller_without_a_shell_fails(self):
        results = [tested("frontend-web", "open"), untested(network_policy.GATEWAY)]

        failures, _, _ = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual([f"{network_policy.GATEWAY} has neither nc nor bash and took no guest container, so the check could not run from it"], failures)

    def test_a_required_caller_without_a_running_pod_fails(self):
        results = [tested(network_policy.GATEWAY, "open")]

        failures, _, _ = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual(["frontend-web has no running pod, so the check could not run from it"], failures)

    def test_a_connection_that_differs_from_the_policies_fails(self):
        results = [tested("frontend-web", "open"), tested(network_policy.GATEWAY, "open"), tested("money-service", "open")]

        failures, _, _ = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual([f"money-service -> {TARGET}: open, expected closed"], failures)

    def test_a_probe_that_cannot_reach_its_own_listener_fails(self):
        probe = (policy_check.PROBE, policy_check.PROBE, True, {TARGET: "closed", policy_check.CONTROL: "closed"})

        failures, _, _ = policy_check.judge([probe], TARGETS, ALLOWED, {policy_check.PROBE})

        self.assertEqual([f"{policy_check.PROBE} cannot open its own listener on {policy_check.CONTROL}, so its refused connections prove nothing"], failures)

    def test_a_tool_that_crashes_is_not_a_refused_connection(self):
        results = [tested("frontend-web", "open"), tested(network_policy.GATEWAY, "open"), tested("money-service", "crashed")]

        failures, _, _ = policy_check.judge(results, TARGETS, ALLOWED, REQUIRED)

        self.assertEqual([f"money-service -> {TARGET}: crashed, expected closed"], failures)


class Reach(unittest.TestCase):
    def reach(self, nc):
        with tempfile.TemporaryDirectory() as work:
            tool = os.path.join(work, "nc")
            with open(tool, "w", encoding="utf-8") as handle:
                handle.write(f"#!/bin/sh\n{nc}\n")
            os.chmod(tool, stat.S_IRWXU)
            env = {"PATH": f"{work}:{os.environ['PATH']}"}
            output = subprocess.run(["sh", "-c", policy_check.REACH, "reach", TARGET], capture_output=True, text=True, env=env, check=True).stdout
        return policy_check.outcome_of(output)

    def test_a_connection_that_opens_is_open(self):
        self.assertEqual({TARGET: "open"}, self.reach("exit 0"))

    def test_a_connection_that_is_refused_or_times_out_is_closed(self):
        self.assertEqual({TARGET: "closed"}, self.reach("exit 1"))
        self.assertEqual({TARGET: "closed"}, self.reach("kill -ALRM $$"))

    def test_a_tool_killed_by_a_fault_is_crashed(self):
        self.assertEqual({TARGET: "crashed"}, self.reach("kill -SEGV $$"))


if __name__ == "__main__":
    unittest.main()
