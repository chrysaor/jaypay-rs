import copy
import json
import pathlib
import subprocess
import unittest
from unittest.mock import patch

import dev_identity
import render_dev


def deployment(jobs=False):
    service = "payment-service"
    name = service + ("-jobs" if jobs else "")
    container = {
        "name": service,
        "env": [{"name": "SERVICE_IDENTITY", "value": "proven"},
                {"name": "SERVICE_MONEY_URL", "value": "http://money-service:8080"}],
        "volumeMounts": [{"name": "service-tokens", "mountPath": "/var/run/jaypay/service-tokens", "readOnly": True}],
    }
    sources = [{"serviceAccountToken": {"path": "money-service", "audience": "money-service", "expirationSeconds": 600}}]
    volumes = [{"name": "service-tokens", "projected": {"sources": sources}}]
    metadata = {}
    if not jobs:
        metadata["annotations"] = {"jaypay.io/gateway-account": "system:serviceaccount:envoy-gateway-system:envoy-dev-gateway-"}
        container["volumeMounts"].append({"name": "identity", "mountPath": "/var/run/jaypay/identity", "readOnly": True})
        volumes.append({"name": "identity", "projected": {"sources": [{"serviceAccountToken": {"path": "token"}}]}})
    pod = {"serviceAccountName": service, "containers": [container], "volumes": volumes}
    return {"kind": "Deployment", "metadata": {"name": name}, "spec": {"template": {"metadata": metadata, "spec": pod}}}


class DevIdentityTest(unittest.TestCase):
    def setUp(self):
        expected = [deployment(), deployment(True)]
        self.actual = copy.deepcopy(expected)
        self.rendered = {"expected": expected, "actual": self.actual}
        self.pod = self.actual[0]["spec"]["template"]["spec"]

    def check(self):
        dev_identity.compare(self.rendered, ["payment-service"])

    def test_the_candidate_and_selected_chart_may_differ_outside_identity(self):
        self.pod["containers"][0]["image"] = "example/payment-service"
        self.check()

    def test_missing_or_overridden_identity_stops_both_kinds_of_workload(self):
        for index in (0, 1):
            env = self.actual[index]["spec"]["template"]["spec"]["containers"][0]["env"]
            for value in ("declared", "", "private-setting"):
                with self.subTest(index=index, value=value), self.assertRaises(dev_identity.Incompatible) as caught:
                    env[0]["value"] = value
                    self.check()
                self.assertNotIn("private-setting", str(caught.exception))
            env[0]["value"] = "proven"

    def test_longer_service_or_job_credentials_are_refused(self):
        for i in (0, 1):
            sources = self.actual[i]["spec"]["template"]["spec"]["volumes"][0]["projected"]["sources"]
            with self.subTest(i=i), self.assertRaisesRegex(dev_identity.Incompatible, "lifetime"):
                sources[0]["serviceAccountToken"]["expirationSeconds"] = 3600
                self.check()
            sources[0]["serviceAccountToken"]["expirationSeconds"] = 600

    def test_invalid_destinations_fail_even_if_the_hostname_matches(self):
        for url in ("ftp://money-service:8080", "http://money-service:90000"):
            self.pod["containers"][0]["env"][1]["value"] = url
            with self.subTest(url=url), self.assertRaisesRegex(dev_identity.Incompatible, "URL"):
                self.check()

    def test_the_service_and_job_must_reach_the_candidate_endpoint(self):
        for workload in self.actual:
            endpoint = workload["spec"]["template"]["spec"]["containers"][0]["env"][1]
            original = endpoint["value"]
            for url in ("http://money-service:9080", "http://money-service", "https://money-service:8080",
                        "http://money-service:8080/other", "http://private-setting@money-service:8080",
                        "http://money-service:8080?private-setting", "http://money-service:8080#private-setting"):
                with self.subTest(name=workload["metadata"]["name"], url=url):
                    endpoint["value"] = url
                    with self.assertRaises(dev_identity.Incompatible) as caught:
                        self.check()
                    self.assertNotIn(url, str(caught.exception))
                    self.assertNotIn("private-setting", str(caught.exception))
            endpoint["value"] = original

    def test_an_explicit_default_port_keeps_the_same_endpoint_and_token_audience(self):
        for scheme, port in (("http", 80), ("https", 443)):
            for side in self.rendered.values():
                for workload in side:
                    workload["spec"]["template"]["spec"]["containers"][0]["env"][1]["value"] = f"{scheme}://money-service"
            self.pod["containers"][0]["env"][1]["value"] += f":{port}/"
            self.check()

    def test_the_job_must_survive_a_chart_override(self):
        self.actual.pop()
        with self.assertRaisesRegex(dev_identity.Incompatible, "payment-service-jobs"):
            self.check()

    def test_the_gateway_account_is_environment_specific(self):
        self.actual[0]["spec"]["template"]["metadata"]["annotations"]["jaypay.io/gateway-account"] = "other"
        with self.assertRaisesRegex(dev_identity.Incompatible, "gatewayAccount"):
            self.check()

    def test_the_job_cannot_use_another_service_account(self):
        self.actual[1]["spec"]["template"]["spec"]["serviceAccountName"] = "banking-service"
        with self.assertRaisesRegex(dev_identity.Incompatible, "payment-service-jobs"):
            self.check()

    def test_a_matching_projection_for_the_wrong_destination_still_fails(self):
        self.pod["containers"][0]["env"][1]["value"] = "http://banking-service:8080"
        projected = self.pod["volumes"][0]["projected"]["sources"][0]["serviceAccountToken"]
        projected.update(path="banking-service", audience="banking-service")
        with self.assertRaisesRegex(dev_identity.Incompatible, "destinations"):
            self.check()

    def test_every_token_must_be_read_only_and_have_the_right_path_and_audience(self):
        for key in ("path", "audience"):
            with self.subTest(key=key), self.assertRaisesRegex(dev_identity.Incompatible, "audiences"):
                projected = self.pod["volumes"][0]["projected"]["sources"][0]["serviceAccountToken"]
                projected[key] = "other"
                self.check()
            projected[key] = "money-service"
        self.pod["containers"][0]["volumeMounts"][0]["readOnly"] = False
        with self.assertRaisesRegex(dev_identity.Incompatible, "mount"):
            self.check()

    def test_failed_or_truncated_render_never_leaks_values_or_passes(self):
        line = json.dumps({"deployments": [deployment()]}).encode() + b"\n"
        for status, output in [(1, line * 2), (0, line), (0, b"private-setting")]:
            result = subprocess.CompletedProcess([], status, output, b"private-setting")
            with self.subTest(status=status), patch("render_dev.subprocess.run", return_value=result), self.assertRaises(ValueError) as caught:
                render_dev.render(pathlib.Path.cwd(), ["payment-service"])
            self.assertNotIn("private-setting", str(caught.exception))

    def test_root_stages_readable_inputs_behind_a_private_directory(self):
        import tempfile

        def inspect(root, names):
            self.assertEqual(root.parent.stat().st_mode & 0o077, 0)
            self.assertTrue(root.stat().st_mode & 0o001)
            self.assertTrue((root / "actual/deploy/envs/dev/service.yaml").stat().st_mode & 0o004)
            raise ValueError("checked permissions")

        with tempfile.TemporaryDirectory() as private:
            base = pathlib.Path(private)
            env = base / "deploy/envs/dev"
            (env / "service").mkdir(parents=True)
            (env / "service.yaml").write_text("SERVICE_IDENTITY")
            (env / "service/payment-service.yaml").touch()
            def snapshot(commit, target):
                if commit == "candidate":
                    return base / "deploy"
                return target / "deploy"

            with patch("dev_identity.snapshot", side_effect=snapshot), patch("dev_identity.os.getuid", return_value=0):
                with patch("render_dev.render", side_effect=inspect), self.assertRaisesRegex(ValueError, "checked permissions"):
                    dev_identity.check(env, "candidate", "different", "proposed")
