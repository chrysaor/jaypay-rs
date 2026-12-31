import unittest
from unittest.mock import patch

from compose_probe import arguments, command


class ComposeProbe(unittest.TestCase):
    def test_each_internal_request_mounts_only_its_own_audience(self):
        for service in ("banking-service", "money-service", "wallet-service"):
            with self.subTest(service=service):
                args = command(f"http://{service}:8080/ledger/reconciliation")
                self.assertEqual(args[args.index("--network") + 1], "jaypay_default")
                self.assertEqual(args.count("--mount"), 1)
                mount = args[args.index("--mount") + 1].split(",")
                self.assertIn("src=jaypay_identity-gateway", mount)
                self.assertIn("readonly", mount)
                self.assertIn(f"volume-subpath=service-tokens/{service}", mount)
                self.assertIn("X-JayPay-Service: gateway", args)
                self.assertIn("X-JayPay-Service-Token: {{proof}}", args)
                self.assertNotIn("--location", args)
                self.assertEqual(args[args.index("--noproxy") + 1], "*")

    def test_another_project_and_one_instance_are_named_by_the_caller(self):
        args = command("http://payment-service:8080/payment/jobs/pay-merchants-by-batch", project="jaypay-rehearsal",
                       audiences=("payment-service",), instance="jaypay-rehearsal-payment-service-2")
        self.assertEqual(args[args.index("--network") + 1], "jaypay-rehearsal_default")
        mount = args[args.index("--mount") + 1].split(",")
        self.assertIn("src=jaypay-rehearsal_identity-gateway", mount)
        self.assertIn("volume-subpath=service-tokens/payment-service", mount)
        self.assertEqual(args[args.index("--connect-to") + 1],
                         "payment-service:8080:jaypay-rehearsal-payment-service-2:8080")
        self.assertNotIn("--mount", command("http://payment-service:8080/health"))
        for instance in ("jaypay-payment-service-1", "jaypay-rehearsal-money-service-1",
                         "jaypay-rehearsal-payment-service-x", "evil:80"):
            with self.subTest(instance=instance), self.assertRaises(ValueError):
                command("http://payment-service:8080/health", project="jaypay-rehearsal", instance=instance)

    def test_another_project_is_asked_with_its_own_files(self):
        from compose_probe import require_stack
        with patch.dict("os.environ", {}, clear=True), patch(
            "compose_probe.subprocess.check_output", side_effect=["unix:///docker.sock", '{"Service": "compose-identity"}\n']
        ) as ps:
            with self.assertRaises(SystemExit):
                require_stack("jaypay-rehearsal", "build/rehearsal.env", ("build/a.json", "build/b.json"))
            asked = ps.call_args.args[0]
            self.assertEqual(asked[asked.index("-p") + 1], "jaypay-rehearsal")
            self.assertEqual(asked[asked.index("--env-file") + 1], "build/rehearsal.env")
            self.assertEqual([asked[i + 1] for i, word in enumerate(asked) if word == "-f"],
                             ["infra/docker/compose.yaml", "build/a.json", "build/b.json"])

    def test_other_services_receive_no_credentials(self):
        args = command("http://membership-service:8080/health")
        self.assertNotIn("--mount", args)
        self.assertNotIn("--expand-header", args)

    def test_refuse_another_origin_or_curl_expansion(self):
        for url in ("http://localhost:8080/", "http://money-service:8080@host/",
                    "http://money-service:8080.evil/", "http://money-service:8080",
                    "http://money-service:8080/\nurl = bad", "http://{money,wallet}-service:8080/"):
            with self.subTest(url=url), self.assertRaises(ValueError):
                command(url)

    def test_issuer_alone_is_not_a_stack(self):
        from compose_probe import require_stack
        with patch.dict("os.environ", {}, clear=True), patch(
            "compose_probe.subprocess.check_output", side_effect=["unix:///docker.sock", '{"Service": "compose-identity"}\n']
        ) as ps:
            with self.assertRaises(SystemExit):
                require_stack()
            self.assertEqual(ps.call_args.args[0], ["docker", "compose", "-p", "jaypay", "-f", "infra/docker/compose.yaml",
                                                    "ps", "--status", "running", "--format", "json"])

    def test_a_call_can_leave_the_proof_out_or_carry_it_under_another_name(self):
        url = "http://money-service:8080/ledger/reconciliation"
        bare = command(url, proof=False)
        self.assertNotIn("--mount", bare)
        self.assertFalse([word for word in bare if "X-JayPay-Service" in word])
        named = command(url, name="banking-service")
        self.assertEqual(named.count("--mount"), 1)
        self.assertIn("X-JayPay-Service: banking-service", named)
        self.assertNotIn("X-JayPay-Service: gateway", named)
        self.assertEqual(arguments([url]), command(url))
        self.assertEqual(arguments(["--unproven", url]), bare)
        self.assertEqual(arguments(["--named", "banking-service", url]), named)
        for words in ([], ["--unproven"], ["--named", url], ["--named", "bad name", url], ["--other", url], [url, url]):
            with self.subTest(words=words), self.assertRaises(SystemExit):
                arguments(words)

    def test_the_project_of_the_shell_is_the_one_that_is_asked(self):
        with patch.dict("os.environ", {"COMPOSE_PROJECT_NAME": "jaypay-trial"}):
            args = command("http://money-service:8080/ledger/reconciliation")
            self.assertEqual(args[args.index("--network") + 1], "jaypay-trial_default")
            self.assertIn("src=jaypay-trial_identity-gateway", args[args.index("--mount") + 1].split(","))
            named = command("http://money-service:8080/ledger/reconciliation", "jaypay-rehearsal")
            self.assertEqual(named[named.index("--network") + 1], "jaypay-rehearsal_default")

    def test_a_stack_that_accepts_a_declared_gateway_is_refused(self):
        from compose_probe import require_refusal
        for status in ("200", "404", "503"):
            with self.subTest(status=status), patch("compose_probe.subprocess.check_output", return_value=status), self.assertRaises(SystemExit):
                require_refusal()

    def test_only_local_project_bindings_are_accepted(self):
        from compose_probe import check_ports, PORTS
        rows = [{"Service": name, "Publishers": [
            {"URL": "127.0.0.1", "PublishedPort": port, "TargetPort": target, "Protocol": "tcp"}
            for port, target in ports.items()]} for name, ports in PORTS.items()]
        check_ports(rows)
        for change in ({"URL": "0.0.0.0"}, {"PublishedPort": 20000}, {"TargetPort": 3333}, {"Protocol": "udp"}):
            with self.subTest(change=change), self.assertRaises(SystemExit):
                check_ports([*rows[1:], dict(rows[0], Publishers=[dict(rows[0]["Publishers"][0], **change), *rows[0]["Publishers"][1:]])])

    def test_a_remote_docker_context_is_refused_before_compose(self):
        from compose_probe import require_stack
        with patch.dict("os.environ", {}, clear=True), patch("compose_probe.subprocess.check_output", return_value="ssh://remote") as check:
            with self.assertRaises(SystemExit):
                require_stack()
            self.assertEqual(check.call_count, 1)
