import json
import types
import unittest

import enforcement

IMAGE = "busybox:1@sha256:" + "5" * 64


class Cluster:
    def __init__(self, enforces=True, reachable=True, address="10.0.0.7", slow=0):
        self.enforces, self.reachable, self.address, self.slow = enforces, reachable, address, slow
        self.calls, self.applied, self.policy = [], [], False

    def __call__(self, *args, stdin=None, check=True):
        self.calls.append(" ".join(args))
        code, out = 0, ""
        if args[0] == "apply":
            applied = json.loads(stdin)
            self.applied.append(applied)
            self.policy = self.policy or applied["kind"] == "NetworkPolicy"
        elif "exec" in args:
            refused = self.policy and self.enforces
            if refused and self.slow:
                self.slow -= 1
                refused = False
            code = 0 if self.reachable and not refused else 1
        elif "jsonpath={.status.podIP}" in args:
            out = self.address
        return types.SimpleNamespace(returncode=code, stdout=out, stderr="")


def run(cluster):
    enforcement.check(cluster, IMAGE, sleep=lambda seconds: None, tries=3)


class EnforcementTest(unittest.TestCase):
    def test_a_cluster_that_refuses_the_call_once_the_policy_is_there_passes(self):
        cluster = Cluster()
        run(cluster)
        self.assertEqual([item["kind"] for item in cluster.applied], ["Namespace", "Pod", "Pod", "NetworkPolicy"])

    def test_a_cluster_that_still_lets_the_call_through_fails_and_names_the_add_on(self):
        with self.assertRaises(enforcement.Failed) as raised:
            run(Cluster(enforces=False))
        self.assertIn("does not enforce NetworkPolicy", str(raised.exception))
        self.assertIn("enableNetworkPolicy", str(raised.exception))

    def test_a_cluster_that_takes_a_moment_to_enforce_the_policy_passes(self):
        run(Cluster(slow=2))

    def test_a_call_that_fails_before_any_policy_proves_nothing_and_fails(self):
        cluster = Cluster(reachable=False)
        with self.assertRaises(enforcement.Failed) as raised:
            run(cluster)
        self.assertIn("proves nothing", str(raised.exception))
        self.assertEqual([item["kind"] for item in cluster.applied], ["Namespace", "Pod", "Pod"])

    def test_a_listener_without_an_address_fails(self):
        with self.assertRaises(enforcement.Failed):
            run(Cluster(address=""))

    def test_the_namespace_is_deleted_whether_the_check_passes_or_fails(self):
        for cluster in (Cluster(), Cluster(enforces=False), Cluster(reachable=False)):
            try:
                run(cluster)
            except enforcement.Failed:
                pass
            self.assertEqual(cluster.calls[-1], f"delete namespace {enforcement.NAMESPACE} --ignore-not-found --wait=false")

    def test_the_policy_selects_the_listener_and_allows_no_caller(self):
        policy = enforcement.refuse_every_caller()
        self.assertEqual(policy["spec"]["podSelector"], {"matchLabels": {enforcement.NAME: enforcement.LISTENER}})
        self.assertEqual(policy["spec"]["policyTypes"], ["Ingress"])
        self.assertNotIn("ingress", policy["spec"])

    def test_the_pods_keep_the_restricted_pod_rules(self):
        for item in enforcement.objects(IMAGE)[1:]:
            self.assertTrue(item["spec"]["securityContext"]["runAsNonRoot"])
            container = item["spec"]["containers"][0]
            self.assertEqual(container["image"], IMAGE)
            self.assertFalse(container["securityContext"]["allowPrivilegeEscalation"])
            self.assertEqual(container["securityContext"]["capabilities"], {"drop": ["ALL"]})


if __name__ == "__main__":
    unittest.main()
