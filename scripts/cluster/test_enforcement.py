import json
import types
import unittest

import enforcement

IMAGE = "busybox:1@sha256:" + "5" * 64


class Cluster:
    def __init__(self, enforces=True, reachable=True, address="10.0.0.7", slow=0):
        self.enforces, self.reachable, self.address, self.slow = enforces, reachable, address, slow
        self.calls, self.applied, self.policy = [], [], False
        self.probes = []

    def __call__(self, *args, stdin=None, check=True):
        self.calls.append(" ".join(args))
        out = ""
        if args[0] == "apply":
            applied = json.loads(stdin)
            self.applied.append(applied)
            self.policy = self.policy or applied["kind"] == "NetworkPolicy"
        elif "exec" in args:
            caller = args[args.index("exec") + 1]
            refused = self.policy and self.enforces and caller == enforcement.CALLER
            if refused and self.slow:
                self.slow -= 1
                refused = False
            out = "open" if self.reachable and not refused else "closed"
            self.probes.append((caller, out))
        elif "jsonpath={.status.podIP}" in args:
            out = self.address
        elif "networkpolicy" in args and "delete" in args:
            self.policy = False
        return types.SimpleNamespace(returncode=0, stdout=out, stderr="")


def run(cluster):
    enforcement.check(cluster, IMAGE, sleep=lambda seconds: None, tries=3)


class EnforcementTest(unittest.TestCase):
    def test_only_the_control_can_reach_the_listener_until_the_policy_is_removed(self):
        cluster = Cluster()
        run(cluster)
        self.assertEqual([item["kind"] for item in cluster.applied], ["Pod", "Pod", "Pod", "NetworkPolicy"])
        self.assertEqual(cluster.probes, [
            ("caller", "open"), ("control", "open"),
            ("caller", "closed"), ("control", "open"), ("caller", "closed"),
            ("caller", "open"), ("control", "open"),
        ])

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
        self.assertEqual([item["kind"] for item in cluster.applied], ["Pod", "Pod", "Pod"])

    def test_a_listener_without_an_address_fails(self):
        with self.assertRaises(enforcement.Failed):
            run(Cluster(address=""))

    def test_two_checks_never_use_the_same_namespace_and_remove_only_their_own(self):
        namespaces = set()
        for cluster in (Cluster(), Cluster(enforces=False), Cluster(reachable=False)):
            try:
                run(cluster)
            except enforcement.Failed:
                pass
            namespace = cluster.calls[0].removeprefix("create namespace ")
            self.assertTrue(namespace.startswith(enforcement.NAMESPACE + "-"))
            self.assertNotIn(namespace, namespaces)
            namespaces.add(namespace)
            for item in cluster.applied:
                self.assertEqual(item["metadata"]["namespace"], namespace)
            self.assertEqual(cluster.calls[-1], f"delete namespace {namespace} --ignore-not-found --wait=false")

    def test_a_namespace_that_already_exists_is_neither_used_nor_removed(self):
        calls = []

        def occupied(*args, **kwargs):
            calls.append(args)
            raise enforcement.Failed("AlreadyExists")

        with self.assertRaises(enforcement.Failed):
            run(occupied)
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][:2], ("create", "namespace"))

    def test_a_failed_exec_or_bad_output_does_not_prove_that_the_policy_worked(self):
        for code, out in [(1, "closed"), (1, ""), (0, ""), (0, "error")]:
            cluster = Cluster()

            def interrupted(*args, **kwargs):
                if "exec" in args and cluster.policy:
                    return types.SimpleNamespace(returncode=code, stdout=out, stderr="Forbidden")
                return cluster(*args, **kwargs)

            with self.subTest(code=code, out=out), self.assertRaisesRegex(enforcement.Failed, "could not measure"):
                run(interrupted)

    def test_a_listener_that_stops_after_the_policy_is_applied_fails(self):
        cluster = Cluster()

        def stopped(*args, **kwargs):
            if cluster.policy:
                cluster.reachable = False
            return cluster(*args, **kwargs)

        with self.assertRaises(enforcement.Failed):
            run(stopped)

    def test_a_caller_that_cannot_reconnect_after_removing_the_policy_fails(self):
        cluster = Cluster()

        def stuck(*args, **kwargs):
            if "networkpolicy" in args and "delete" in args:
                cluster.reachable = False
            return cluster(*args, **kwargs)

        with self.assertRaisesRegex(enforcement.Failed, "after the NetworkPolicy is removed"):
            run(stuck)

    def test_the_policy_selects_the_listener_and_allows_only_the_control(self):
        policy = enforcement.allow_control_only("test")
        self.assertEqual(policy["spec"]["podSelector"], {"matchLabels": {enforcement.NAME: enforcement.LISTENER}})
        self.assertEqual(policy["spec"]["policyTypes"], ["Ingress"])
        self.assertEqual(policy["spec"]["ingress"], [{
            "from": [{"podSelector": {"matchLabels": {enforcement.NAME: enforcement.CONTROL}}}],
            "ports": [{"port": enforcement.PORT, "protocol": "TCP"}],
        }])

    def test_the_pods_keep_the_restricted_pod_rules(self):
        for item in enforcement.pods("test", IMAGE):
            self.assertTrue(item["spec"]["securityContext"]["runAsNonRoot"])
            container = item["spec"]["containers"][0]
            self.assertEqual(container["image"], IMAGE)
            self.assertFalse(container["securityContext"]["allowPrivilegeEscalation"])
            self.assertEqual(container["securityContext"]["capabilities"], {"drop": ["ALL"]})


if __name__ == "__main__":
    unittest.main()
