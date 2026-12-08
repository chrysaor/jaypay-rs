#!/usr/bin/env python3
import unittest

import collector_start


def daemon_set(init_containers=None, endpoint="tcp://clickhouse:9000?dial_timeout=10s"):
    spec = {"containers": [{"name": "otel-collector"}]}
    if init_containers is not None:
        spec["initContainers"] = init_containers
    return [
        {"kind": "ConfigMap", "metadata": {"name": "otel-collector-files"},
         "data": {"config.yaml": f"exporters:\n  clickhouse:\n    endpoint: {endpoint}\n    create_schema: true\n"}},
        {"kind": "DaemonSet", "metadata": {"name": "otel-collector"}, "spec": {"template": {"spec": spec}}},
    ]


def waiting(host, port):
    return {"name": "wait-for-clickhouse", "command": ["sh", "-c", 'until nc -z -w 2 "$0" "$1"; do sleep 1; done', host, port]}


class CollectorStart(unittest.TestCase):
    def test_a_collector_that_waits_for_its_store_has_no_problem(self):
        self.assertEqual(collector_start.problems(daemon_set([waiting("clickhouse", "9000")])), [])

    def test_a_collector_without_an_init_container_is_named(self):
        self.assertEqual(collector_start.problems(daemon_set()), [
            "otel-collector: no init container waits for clickhouse:9000, so the Collector exits when it starts before the store of its exporter clickhouse answers"])

    def test_a_wait_for_another_address_is_named(self):
        self.assertEqual(len(collector_start.problems(daemon_set([waiting("clickhouse", "8123")]))), 1)
        self.assertEqual(len(collector_start.problems(daemon_set([waiting("postgres", "9000")]))), 1)

    def test_an_exporter_that_creates_nothing_at_its_start_needs_no_wait(self):
        manifests = daemon_set()
        manifests[0]["data"]["config.yaml"] = manifests[0]["data"]["config.yaml"].replace("create_schema: true", "create_schema: false")
        self.assertEqual(collector_start.problems(manifests), [])

    def test_a_stack_without_a_collector_has_no_problem(self):
        self.assertEqual(collector_start.problems([{"kind": "Deployment", "metadata": {"name": "money-service"}}]), [])


if __name__ == "__main__":
    unittest.main()
