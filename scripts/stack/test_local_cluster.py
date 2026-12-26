import argparse
import contextlib
import io
import json
import os
import unittest
from unittest import mock

import load
import local_cluster
import traffic as base
from local_cluster import CONTEXT, Cluster, capacity, connection_samples, connections, containers, on_this_machine, quantity, stated, used

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.normpath(os.path.join(HERE, "../.."))
ELSEWHERE = "https://0123456789ABCDEF.gr7.ap-northeast-1.eks.amazonaws.com"


def example(name):
    with open(os.path.join(HERE, "examples", name)) as file:
        return file.read()


class Answered:
    def __init__(self, stdout="", returncode=0, stderr=""):
        self.stdout = stdout
        self.returncode = returncode
        self.stderr = stderr


class FakeKubectl:
    def __init__(self, server, answers=None):
        self.server = server
        self.answers = answers or {}
        self.commands = []

    def __call__(self, command, **_):
        self.commands.append(command)
        words = command[5:]
        if words[:2] == ["config", "view"]:
            return Answered(self.server) if self.server is not None else Answered(returncode=1, stderr="error: context was not found for specified context: kind-jaypay")
        for part, answer in self.answers.items():
            if part in " ".join(words):
                return Answered(answer)
        return Answered(returncode=1, stderr="the fake cluster has no answer")


def cluster(server, answers=None):
    kubectl = FakeKubectl(server, answers)
    return Cluster(ROOT, argparse.Namespace(), run=kubectl), kubectl


class LocalClusterTest(unittest.TestCase):
    def test_a_context_that_is_not_a_cluster_of_this_machine_is_refused_before_anything_is_read_or_forwarded(self):
        found, kubectl = cluster(ELSEWHERE)
        with mock.patch.object(local_cluster.subprocess, "Popen") as started, self.assertRaises(base.ConfigError) as refused:
            found.__enter__()
        self.assertIn(ELSEWHERE, str(refused.exception))
        self.assertIn("not on this machine", str(refused.exception))
        self.assertEqual([command[5:7] for command in kubectl.commands], [["config", "view"]])
        started.assert_not_called()

    def test_a_kubeconfig_without_the_context_of_the_local_cluster_is_refused(self):
        found, kubectl = cluster(None)
        with mock.patch.object(local_cluster.subprocess, "Popen") as started, self.assertRaises(base.ConfigError) as refused:
            found.__enter__()
        self.assertIn(f"no context {CONTEXT}", str(refused.exception))
        self.assertEqual(len(kubectl.commands), 1)
        started.assert_not_called()

    def test_a_start_that_fails_after_a_port_was_forwarded_leaves_no_forward_behind(self):
        found, _ = cluster("https://127.0.0.1:52341", {"get service --output": "service/envoy-local-gateway\n", '@.name=="web"': "8090"})
        with mock.patch.object(local_cluster, "Forward") as forward, self.assertRaises(base.ConfigError):
            forward.return_value.port = 8090
            found.__enter__()
        forward.assert_called_once()
        forward.return_value.stop.assert_called_once_with()

    def test_the_load_ends_with_the_refusal_and_signs_nobody_up(self):
        kubectl = FakeKubectl(ELSEWHERE)
        said = io.StringIO()
        with mock.patch.object(local_cluster.subprocess, "run", kubectl), mock.patch.object(local_cluster.subprocess, "Popen") as started, mock.patch.object(load.base, "Traffic") as traffic, contextlib.redirect_stderr(said):
            self.assertEqual(load.main(["--stack", "kubernetes"]), 2)
        self.assertIn("not on this machine", said.getvalue())
        traffic.assert_not_called()
        started.assert_not_called()

    def test_every_call_names_the_kubeconfig_of_the_local_cluster_and_its_context(self):
        found, kubectl = cluster("https://127.0.0.1:52341", {"exec postgres-0": "1766739600.5\n"})
        self.assertEqual(found.rows("money", "SELECT extract(epoch FROM now())"), [["1766739600.5"]])
        self.assertEqual(kubectl.commands[0][:5], ["kubectl", "--kubeconfig", os.path.join(ROOT, "build/k8s/kubeconfig"), "--context", "kind-jaypay"])
        self.assertEqual(kubectl.commands[0][5:], ["--namespace", "local", "exec", "postgres-0", "--", "psql", "-U", "jaypay", "-d", "money", "-tA", "-F", "\t", "-c", "SELECT extract(epoch FROM now())"])

    def test_a_server_is_on_this_machine_only_at_a_loopback_address(self):
        self.assertTrue(on_this_machine("https://127.0.0.1:6443"))
        self.assertTrue(on_this_machine("https://localhost:6443"))
        self.assertTrue(on_this_machine("https://[::1]:6443"))
        self.assertFalse(on_this_machine(ELSEWHERE))
        self.assertFalse(on_this_machine("https://127.0.0.1.example.com:6443"))
        self.assertFalse(on_this_machine("https://10.0.0.5:6443"))
        self.assertFalse(on_this_machine(""))

    def test_a_statement_psql_refuses_ends_the_run_with_what_psql_said(self):
        found, _ = cluster("https://127.0.0.1:52341")
        with self.assertRaises(base.ConfigError) as failed:
            found.rows("money", "SELECT 1")
        self.assertEqual(str(failed.exception), "psql on money failed: the fake cluster has no answer")

    def test_a_quantity_of_kubernetes_is_read_as_a_number(self):
        self.assertEqual(quantity("500m"), 0.5)
        self.assertEqual(quantity("4"), 4)
        self.assertEqual(quantity("64Mi"), 67108864)
        self.assertEqual(quantity("8128940Ki"), 8324034560)
        with self.assertRaises(ValueError):
            quantity("many")

    def test_the_summary_of_the_kubelet_gives_the_cpu_and_the_working_set_of_each_pod_of_the_namespace(self):
        found = used(json.loads(example("kubelet-stats-summary.json")), "local")
        self.assertEqual(sorted(found), ["money-service-5b8d7c6f4-starting", "postgres-0", "wallet-service-7c9f8d6b5-x2x4q"])
        self.assertEqual(found["wallet-service-7c9f8d6b5-x2x4q"], {"cpu": 12.3456789, "memoryBytes": 41943040})
        self.assertEqual(found["postgres-0"], {"cpu": 150.0, "memoryBytes": 629145600})
        self.assertEqual(found["money-service-5b8d7c6f4-starting"], {"cpu": 0.0, "memoryBytes": 0})

    def test_the_pods_give_their_address_their_restarts_and_their_limits(self):
        found = stated(json.loads(example("pods.json")))
        self.assertEqual(found["wallet-service-7c9f8d6b5-x2x4q"], {"address": "10.244.0.31", "restarts": 2, "oomKilled": True, "cores": 0.5, "memoryLimit": 67108864})
        self.assertEqual(found["payment-service-6d5c4b3a2-k8s7p"], {"address": "10.244.0.32", "restarts": 1, "oomKilled": False, "cores": 1.0, "memoryLimit": 134217728})
        self.assertEqual(found["postgres-0"], {"address": "10.244.0.12", "restarts": 0, "oomKilled": False, "cores": None, "memoryLimit": None})
        self.assertEqual(found["money-service-5b8d7c6f4-starting"]["address"], "")

    def test_the_nodes_give_the_cpus_and_the_memory_of_the_cluster(self):
        self.assertEqual(capacity(json.loads(example("nodes.json"))), (4, 8324034560))

    def test_a_pod_is_reported_with_its_peak_against_its_limit_and_with_what_happened_during_the_step(self):
        after = stated(json.loads(example("pods.json")))
        before = {name: {**pod, "restarts": 0, "oomKilled": False} for name, pod in after.items()}
        before["wallet-service-7c9f8d6b5-x2x4q"]["restarts"] = 1
        before["payment-service-6d5c4b3a2-k8s7p"]["restarts"] = 1
        highest = {
            "wallet-service-7c9f8d6b5-x2x4q": {"cpu": 48.26, "memoryBytes": 65011712},
            "payment-service-6d5c4b3a2-k8s7p": {"cpu": 91.0, "memoryBytes": 33554432},
            "postgres-0": {"cpu": 150.0, "memoryBytes": 629145600},
        }
        found = containers(highest, before, after, 4)
        self.assertEqual(found["wallet-service-7c9f8d6b5-x2x4q"], {"cpu": 48.3, "cores": 0.5, "memory": 96.9, "killed": True, "memoryBytes": 65011712, "restarts": 1, "oomKilled": True})
        self.assertEqual(found["payment-service-6d5c4b3a2-k8s7p"], {"cpu": 91.0, "cores": 1.0, "memory": 25.0, "killed": False, "memoryBytes": 33554432, "restarts": 0, "oomKilled": False})
        self.assertEqual(found["postgres-0"], {"cpu": 150.0, "cores": 4, "memory": 0.0, "killed": False, "memoryBytes": 629145600, "restarts": 0, "oomKilled": False})

    def test_a_pod_that_was_killed_for_its_memory_is_named_as_one_that_stops_the_load(self):
        after = stated(json.loads(example("pods.json")))
        before = {name: {**pod, "restarts": 0} for name, pod in after.items()}
        found = containers({"wallet-service-7c9f8d6b5-x2x4q": {"cpu": 10.0, "memoryBytes": 1048576}}, before, after, 4)
        self.assertEqual(load.saturated({"containers": found}, 10), ["the memory limit of wallet-service-7c9f8d6b5-x2x4q: 1.6% of it used, and a process of it was killed or it started again"])

    def test_the_connections_are_counted_for_each_address_at_each_sample(self):
        lines = [(100.0 + index, line) for index, line in enumerate(example("connections-by-address.txt").splitlines())]
        found = connection_samples(lines, 100.0)
        self.assertEqual([sample["at"] for sample in found], [0.0, 5.0])
        self.assertEqual(found[0]["rows"], {"10.244.0.31": {"busy": 3, "open": 10}, "10.244.0.32": {"busy": 1, "open": 10}, "10.244.0.99": {"busy": 0, "open": 2}})

    def test_the_most_connections_at_once_are_reported_for_each_pod_and_for_all(self):
        lines = [(100.0 + index, line) for index, line in enumerate(example("connections-by-address.txt").splitlines())]
        names = {pod["address"]: name for name, pod in stated(json.loads(example("pods.json"))).items() if pod["address"]}
        found = connections(connection_samples(lines, 100.0), names)
        self.assertEqual(found, {
            "samples": 2,
            "busy": 7,
            "open": 22,
            "byAddress": {
                "10.244.0.99": {"busy": 0, "open": 2},
                "payment-service-6d5c4b3a2-k8s7p": {"busy": 1, "open": 10},
                "wallet-service-7c9f8d6b5-x2x4q": {"busy": 7, "open": 10},
            },
        })
        self.assertEqual(connections([], names), {"samples": 0, "busy": 0, "open": 0, "byAddress": {}})

    def test_a_step_reads_the_pods_from_the_kubelet_and_the_connections_from_postgres(self):
        found, kubectl = cluster("https://127.0.0.1:52341", {"get nodes": example("nodes.json"), "get pods": example("pods.json"), "stats/summary": example("kubelet-stats-summary.json")})
        watch = found.watch()
        watch.sample()
        watch.addresses.lines = [(100.0 + index, line) for index, line in enumerate(example("connections-by-address.txt").splitlines())]
        self.assertIn(["get", "--raw", "/api/v1/nodes/jaypay-control-plane/proxy/stats/summary"], [command[5:] for command in kubectl.commands])
        self.assertEqual(watch.containers()["postgres-0"], {"cpu": 150.0, "cores": 4, "memory": 0.0, "killed": False, "memoryBytes": 629145600, "restarts": 0, "oomKilled": False})
        self.assertEqual(watch.also(100.0, 60)["connections"]["byAddress"]["wallet-service-7c9f8d6b5-x2x4q"], {"busy": 7, "open": 10})
        self.assertEqual(watch.also(100.0, 60)["podSamples"], {"read": 0, "failed": 0})
        self.assertEqual((watch.machine_lines, watch.ids), ([], {}))
        self.assertEqual(watch.activity.command[5:], ["--namespace", "local", "exec", "-i", "postgres-0", "--", "psql", "-U", "jaypay", "-d", "postgres", "-tA", "-F", "\t"])
        self.assertEqual(found.capacity(), "4 CPUs and 8324034560 bytes for the nodes of kind-jaypay")

    def test_the_ledger_is_asked_with_a_token_that_no_command_and_no_answer_shows(self):
        minted = os.urandom(12).hex()
        found, kubectl = cluster("https://127.0.0.1:52341", {"get serviceaccounts": "serviceaccount/default\nserviceaccount/envoy-local-gateway-0a1b2c3d\n", "create token": f"{minted}\n"})
        found.money = "http://127.0.0.1:40123"
        asked = []

        class Reply:
            status = 200

            def __enter__(self):
                return self

            def __exit__(self, *_):
                return False

            def read(self):
                return b'{"difference": 0, "unbalancedEntries": 0, "mismatchedWalletCount": 0}'

        def opened(request, timeout=None):
            asked.append(request)
            return Reply()

        with mock.patch.object(local_cluster.urllib.request, "urlopen", opened):
            status, ledger = found.ledger(None)
        self.assertEqual((status, ledger), (200, {"difference": 0, "unbalancedEntries": 0, "mismatchedWalletCount": 0}))
        self.assertEqual(asked[0].full_url, "http://127.0.0.1:40123/ledger/reconciliation")
        self.assertEqual(asked[0].get_header("X-jaypay-service-token"), minted)
        self.assertEqual(asked[0].get_header("X-jaypay-service"), "gateway")
        self.assertEqual(kubectl.commands[-1][5:], ["--namespace", "envoy-gateway-system", "create", "token", "envoy-local-gateway-0a1b2c3d", "--audience", "money-service", "--duration", "10m"])
        self.assertFalse(any(minted in word for command in kubectl.commands for word in command))


class StackArgumentTest(unittest.TestCase):
    def test_the_load_runs_on_the_compose_stack_unless_another_is_named(self):
        self.assertEqual(load.arguments([]).stack, "compose")
        self.assertEqual(load.arguments(["--stack", "kubernetes"]).stack, "kubernetes")
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
            load.arguments(["--stack", "elsewhere"])


if __name__ == "__main__":
    unittest.main()
