import unittest

import network_policy


def service(name, port, target):
    return {"kind": "Service", "metadata": {"name": name}, "spec": {"selector": {network_policy.NAME: name}, "ports": [{"name": target, "port": port, "targetPort": target}]}}


def deployment(name, env):
    return {"kind": "Deployment", "metadata": {"name": name}, "spec": {"template": {
        "metadata": {"labels": {network_policy.NAME: name}},
        "spec": {"containers": [{"env": [{"name": key, "value": value} for key, value in env.items()]}]}}}}


def cron_job(name, env, account):
    return {"kind": "CronJob", "metadata": {"name": name}, "spec": {"jobTemplate": {"spec": {"template": {
        "metadata": {"labels": {network_policy.NAME: name}},
        "spec": {"serviceAccountName": account, "containers": [{"env": [{"name": key, "value": value} for key, value in env.items()]}]}}}}}}


PLATFORM = [service("otel-collector", 4318, "otlp-http")]


class CronJobTest(unittest.TestCase):
    def test_the_pod_of_a_cron_job_calls_under_its_own_label_and_runs_as_the_account_of_its_service(self):
        forgets = cron_job("query-forget", {"DATABASE_URL": "postgres://jaypay@postgres:5432/query"}, "query")

        edges, problems = network_policy.derived_calls([("jaypay", [service("postgres", 5432, "postgres"), forgets], {})])

        self.assertEqual(problems, [])
        self.assertEqual(edges, {("jaypay", "postgres", "postgres", "query-forget")})
        self.assertEqual(network_policy.accounts([forgets]), {"query-forget": "query"})


class CallerProblemsTest(unittest.TestCase):
    CALLERS = {"banking-service": {"POST /banking/info": ["money-service"]}}

    def test_the_callers_of_each_route_match_the_calls_the_environment_makes(self):
        edges = {("banking-service", "http", "money-service"), ("banking-service", "http", network_policy.GATEWAY), ("banking-service", "management", "platform/prometheus")}

        self.assertEqual([], network_policy.caller_problems(self.CALLERS, edges, {"banking-service", "money-service"}))

    def test_a_call_that_no_route_lists_is_a_problem(self):
        edges = {("banking-service", "http", "money-service"), ("banking-service", "http", "payment-service")}

        self.assertEqual(
            ["payment-service calls banking-service, but backend/libs/common/callers.json lists no route of banking-service for it"],
            network_policy.caller_problems(self.CALLERS, edges, {"banking-service"}))

    def test_a_listed_caller_that_makes_no_call_is_a_problem(self):
        self.assertEqual(
            ["backend/libs/common/callers.json lets money-service call banking-service, but nothing in deploy/envs makes that call"],
            network_policy.caller_problems(self.CALLERS, set(), {"banking-service"}))

    def test_an_environment_that_runs_none_of_the_listed_services_has_no_problem(self):
        self.assertEqual([], network_policy.caller_problems(self.CALLERS, set(), set()))

    def test_a_workload_that_runs_as_the_account_of_a_service_calls_under_the_name_of_that_service(self):
        jobs = deployment("money-service-jobs", {})
        jobs["spec"]["template"]["spec"]["serviceAccountName"] = "money-service"
        edges = {("banking-service", "http", "money-service"), ("banking-service", "http", "money-service-jobs")}

        self.assertEqual({"money-service-jobs": "money-service"}, network_policy.accounts([jobs, deployment("money-service", {})]))
        self.assertEqual([], network_policy.caller_problems(self.CALLERS, edges, {"banking-service"}, {"money-service-jobs": "money-service"}))
        self.assertEqual(
            ["backend/libs/common/callers.json lets money-service call banking-service, but nothing in deploy/envs makes that call"],
            network_policy.caller_problems(self.CALLERS, set(), {"banking-service"}, {"money-service-jobs": "money-service"}))
        self.assertEqual(
            ["money-service-jobs calls banking-service, but backend/libs/common/callers.json lists no route of banking-service for it",
             "backend/libs/common/callers.json lets money-service call banking-service, but nothing in deploy/envs makes that call"],
            network_policy.caller_problems(self.CALLERS, {("banking-service", "http", "money-service-jobs")}, {"banking-service"}, {}))

    def test_a_service_that_checks_no_caller_is_not_compared(self):
        edges = {("keycloak", "http", "membership-service")}

        self.assertEqual([], network_policy.caller_problems({}, edges, {"membership-service"}))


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
    def calls(self, peer, **port):
        deny = {"kind": "NetworkPolicy", "metadata": {"name": "default-deny"}, "spec": {"podSelector": {}, "policyTypes": ["Ingress"]}}
        allow = {"kind": "NetworkPolicy", "metadata": {"name": "api"}, "spec": {
            "podSelector": {"matchLabels": {network_policy.NAME: "api"}}, "policyTypes": ["Ingress"],
            "ingress": [{"from": [peer], "ports": [port]}]}}
        return network_policy.allowed_calls([service("api", 8080, "http"), deny, allow], "dev")

    def test_only_the_gateway_of_this_environment_can_satisfy_a_gateway_call(self):
        def gateway(namespace, owner, name):
            return {"namespaceSelector": {"matchLabels": {network_policy.NAMESPACE_LABEL: namespace}},
                    "podSelector": {"matchLabels": {network_policy.GATEWAY_POD_LABEL: name,
                                                    "gateway.envoyproxy.io/owning-gateway-namespace": owner}}}

        proxy = "envoy-gateway-system"
        self.assertEqual(self.calls(gateway(proxy, "dev", "gateway"), port="http"),
                         ({("api", "http", network_policy.GATEWAY)}, []))
        for peer in (gateway("other", "dev", "gateway"), gateway(proxy, "prod", "gateway"), gateway(proxy, "dev", "other")):
            edges, errors = self.calls(peer, port="http")
            self.assertTrue(errors)
            self.assertFalse(edges)

    def test_a_restricted_peer_or_udp_port_does_not_prove_the_required_tcp_call(self):
        labels = {network_policy.NAME: "caller"}
        for selector, port in [
            ({"matchLabels": {**labels, "unmatched": "yes"}}, {"port": "http"}),
            ({"matchLabels": labels, "matchExpressions": [{"key": "extra", "operator": "Exists"}]}, {"port": "http"}),
            ({"matchLabels": labels}, {"port": "http", "protocol": "UDP"}),
            ({"matchLabels": labels}, {"protocol": "TCP"}),
            ({"matchLabels": labels}, {"port": 8080, "endPort": 8090}),
        ]:
            edges, errors = self.calls({"podSelector": selector}, **port)
            self.assertTrue(errors)
            self.assertFalse(edges)


    def test_a_peer_of_another_namespace_is_read_as_that_namespace_and_workload(self):
        deny = {"kind": "NetworkPolicy", "metadata": {"name": "default-deny"}, "spec": {"podSelector": {}, "policyTypes": ["Ingress"]}}
        allow = {"kind": "NetworkPolicy", "metadata": {"name": "otel-collector"}, "spec": {
            "podSelector": {"matchLabels": {network_policy.NAME: "otel-collector"}}, "policyTypes": ["Ingress"],
            "ingress": [{"from": [{"namespaceSelector": {"matchLabels": {network_policy.NAMESPACE_LABEL: "jaypay"}},
                                   "podSelector": {"matchLabels": {network_policy.NAME: "money-service"}}}],
                         "ports": [{"port": "otlp-http"}]}]}}

        edges, problems = network_policy.allowed_calls([*PLATFORM, deny, allow], "dev")

        self.assertEqual([], problems)
        self.assertEqual({("otel-collector", "otlp-http", "jaypay/money-service")}, edges)


if __name__ == "__main__":
    unittest.main()
