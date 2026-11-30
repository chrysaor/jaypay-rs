import unittest

import network_policy


def service(name, port, target):
    return {"kind": "Service", "metadata": {"name": name}, "spec": {"selector": {network_policy.NAME: name}, "ports": [{"name": target, "port": port, "targetPort": target}]}}


def deployment(name, env):
    return {"kind": "Deployment", "metadata": {"name": name}, "spec": {"template": {
        "metadata": {"labels": {network_policy.NAME: name}},
        "spec": {"containers": [{"env": [{"name": key, "value": value} for key, value in env.items()]}]}}}}


PLATFORM = [service("otel-collector", 4318, "otlp-http")]


class DerivedCallsTest(unittest.TestCase):
    def test_a_call_into_another_namespace_names_the_caller_with_its_namespace(self):
        jaypay = [deployment("money-service", {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://otel-collector.platform:4318"})]

        edges, problems = network_policy.derived_calls([("jaypay", jaypay, {}), ("platform", PLATFORM, {})])

        self.assertEqual([], problems)
        self.assertEqual({("platform", "otel-collector", "otlp-http", "jaypay/money-service")}, edges)

    def test_a_short_name_stays_in_the_namespace_of_the_caller(self):
        jaypay = [deployment("money-service", {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://otel-collector:4318"})]

        edges, _ = network_policy.derived_calls([("jaypay", jaypay, {}), ("platform", PLATFORM, {})])

        self.assertEqual(set(), edges)

    def test_a_full_service_name_is_read_as_its_namespace(self):
        jaypay = [deployment("money-service", {"OTEL_EXPORTER_OTLP_ENDPOINT": "http://otel-collector.platform.svc.cluster.local:4318"})]

        edges, _ = network_policy.derived_calls([("jaypay", jaypay, {}), ("platform", PLATFORM, {})])

        self.assertEqual({("platform", "otel-collector", "otlp-http", "jaypay/money-service")}, edges)

    def test_a_daemon_set_calls_what_its_configuration_names(self):
        collector = {"kind": "DaemonSet", "metadata": {"name": "otel-collector"}, "spec": {"template": {
            "metadata": {"labels": {network_policy.NAME: "otel-collector"}},
            "spec": {"containers": [{}], "volumes": [{"name": "files", "configMap": {"name": "otel-collector-files"}}]}}}}
        files = {"otel-collector-files": {"config.yaml": {"exporters": {"clickhouse": {"endpoint": "tcp://clickhouse:9000"}}}}}

        edges, problems = network_policy.derived_calls([("platform", [service("clickhouse", 9000, "native"), collector], files)])

        self.assertEqual([], problems)
        self.assertEqual({("platform", "clickhouse", "native", "otel-collector")}, edges)



class AllowedCallsTest(unittest.TestCase):
    def test_a_peer_of_another_namespace_is_read_as_that_namespace_and_workload(self):
        deny = {"kind": "NetworkPolicy", "metadata": {"name": "default-deny"}, "spec": {"podSelector": {}, "policyTypes": ["Ingress"]}}
        allow = {"kind": "NetworkPolicy", "metadata": {"name": "otel-collector"}, "spec": {
            "podSelector": {"matchLabels": {network_policy.NAME: "otel-collector"}}, "policyTypes": ["Ingress"],
            "ingress": [{"from": [{"namespaceSelector": {"matchLabels": {network_policy.NAMESPACE_LABEL: "jaypay"}},
                                   "podSelector": {"matchLabels": {network_policy.NAME: "money-service"}}}],
                         "ports": [{"port": "otlp-http"}]}]}}

        edges, problems = network_policy.allowed_calls([*PLATFORM, deny, allow])

        self.assertEqual([], problems)
        self.assertEqual({("otel-collector", "otlp-http", "jaypay/money-service")}, edges)


if __name__ == "__main__":
    unittest.main()
