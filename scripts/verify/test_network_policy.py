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


class ServicePortsTest(unittest.TestCase):
    def setUp(self):
        self.service = service("api", 8080, "http")
        self.port = self.service["spec"]["ports"][0]
        self.pod = deployment("api", {})
        self.container = {"name": "http", "containerPort": 8080}
        self.pod["spec"]["template"]["spec"]["containers"].append({"ports": [self.container]})

    def problems(self, *others):
        return network_policy.service_port_problems([self.service, self.pod, *others], "dev")

    def test_the_name_number_and_protocol_must_match_on_the_same_port(self):
        self.assertEqual([], self.problems())
        for change in ({"name": "web"}, {"containerPort": 8081}, {"protocol": "UDP"}):
            with self.subTest(change=change):
                self.pod["spec"]["template"]["spec"]["containers"][1]["ports"] = [self.container | change]
                self.assertEqual(["Service api port 8080 does not match a container port of Deployment api"], self.problems())

    def test_a_named_target_must_also_be_the_service_port_name(self):
        self.port["name"] = "web"
        self.assertTrue(self.problems())
        self.port.update(name="http", targetPort="web")
        self.assertTrue(self.problems())

    def test_a_numeric_or_omitted_target_must_keep_the_service_port_number(self):
        del self.port["targetPort"]
        self.assertEqual([], self.problems())
        self.port["targetPort"] = 8080
        self.assertEqual([], self.problems())
        self.port["targetPort"] = self.container["containerPort"] = 8081
        self.assertTrue(self.problems())

    def test_an_unnamed_port_can_use_an_explicit_protocol(self):
        del self.port["name"], self.port["targetPort"], self.container["name"]
        self.port["protocol"] = self.container["protocol"] = "UDP"
        self.assertEqual([], self.problems())

    def test_every_selected_template_in_the_namespace_must_declare_the_port(self):
        self.service["spec"]["selector"]["tier"] = "web"
        self.pod["spec"]["template"]["metadata"]["labels"]["tier"] = "web"
        worker = deployment("worker", {})
        labels = worker["spec"]["template"]["metadata"]["labels"]
        labels[network_policy.NAME] = "api"
        self.assertEqual([], self.problems(worker))
        labels["tier"] = "web"
        worker["metadata"]["namespace"] = "prod"
        self.assertEqual([], self.problems(worker))
        worker["metadata"]["namespace"] = "dev"
        self.assertEqual(["Service api port 8080 does not match a container port of Deployment worker"], self.problems(worker))

    def test_a_selector_without_a_workload_is_an_error_but_a_service_without_a_selector_is_external(self):
        self.service["spec"]["selector"]["tier"] = "missing"
        self.assertEqual(["Service api selects no workload in dev"], self.problems())
        del self.service["spec"]["selector"]
        self.assertEqual([], self.problems())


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
    def test_a_tcp_call_cannot_use_a_udp_port_even_if_the_container_agrees(self):
        kafka = service("kafka", 9092, "kafka")
        kafka["spec"]["ports"][0]["protocol"] = "UDP"
        broker = deployment("kafka", {})
        broker["spec"]["template"]["spec"]["containers"][0]["ports"] = [{"name": "kafka", "containerPort": 9092, "protocol": "UDP"}]
        for address in ("kafka:9092", "kafka"):
            with self.subTest(address=address):
                manifests = [kafka, broker, deployment("producer", {"BROKER": address})]
                self.assertEqual([], network_policy.service_port_problems(manifests, "dev"))
                edges, problems = network_policy.derived_calls([("dev", manifests, {})])
                self.assertEqual(set(), edges)
                self.assertIn("TCP", problems[0])

    def test_a_udp_port_does_not_hide_the_tcp_port_with_the_same_number(self):
        api = service("api", 8080, "http")
        api["spec"]["ports"].append({"name": "other", "port": 8080, "targetPort": "other", "protocol": "UDP"})
        manifests = [api, deployment("client", {"API": "api:8080"})]
        edges, problems = network_policy.derived_calls([("dev", manifests, {})])
        self.assertEqual([], problems)
        self.assertEqual({("dev", "api", "http", "client")}, edges)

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
