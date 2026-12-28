import json
import unittest
from copy import deepcopy
from io import BytesIO, StringIO, TextIOWrapper
from unittest.mock import patch

from dev_observer import main, observe
from test_rollout import report


SERVICE = "payment-service"
IMAGE = "registry/jaypay-rs-payment-service"
REQUESTS = "rollout_http_server_requests_seconds_count"


def history(kind, items):
    listing = dict(kind=kind, metadata=dict(resourceVersion="123"), items=items)
    return dict(start=810, end=1001, listing=listing, events=[])


def matrix(name, addresses):
    result = []
    for ip in addresses:
        metric = dict(__name__=name, job="jaypay-rollout", namespace="dev", service=SERVICE, instance=ip + ":9080")
        if name == REQUESTS:
            metric.update(method="POST", uri="/payment/request", status="200", outcome="SUCCESS")
        values = [[t, str(100 + (t - 820)) if name == REQUESTS else "1"] for t in range(820, 1000, 10)]
        result.append(dict(metric=metric, values=values))
    return dict(status="success", data=dict(resultType="matrix", result=result))


def capture():
    observed = dict(run_id="run-3", stage="canary-1", report=report())
    expected = dict(environment="dev", policy="dev-v1", run_id="run-3", stage="canary-1", stage_started_at=820)
    artifacts, pods, endpoints = {}, [], []
    addresses = ["10.0.0.1", "10.0.0.2"]
    for cohort, ip, digit in zip(("baseline", "candidate"), addresses, ("c", "d")):
        side = observed["report"][cohort]
        expected[cohort] = dict(revision=side["revision"], digest=side["digest"])
        index = "sha256:" + digit * 64
        artifacts[cohort] = dict(image=SERVICE, name=IMAGE, digest=index, platforms=dict(amd64=side["digest"]))
        ref = dict(name="payment-" + cohort, namespace="dev", uid="uid-" + cohort)
        metadata = dict(**ref, labels={"app.kubernetes.io/name": SERVICE, "pod-template-hash": side["revision"]})
        spec = dict(containers=[dict(name=SERVICE, image=IMAGE + ":dev@" + index)])
        running = dict(name=SERVICE, ready=True, restartCount=0, imageID=IMAGE + "@" + side["digest"])
        status = dict(phase="Running", podIP=ip, conditions=[dict(type="Ready", status="True")],
                      containerStatuses=[running])
        pods.append(dict(metadata=metadata, spec=spec, status=status))
        endpoints.append(dict(targetRef=dict(kind="Pod", **ref), addresses=[ip],
                              conditions=dict(ready=True, serving=True, terminating=False)))
    metadata = dict(namespace="dev", name="payment-svc-a", labels={"kubernetes.io/service-name": SERVICE})
    ports = [dict(name="http", protocol="TCP", port=8080), dict(name="management", protocol="TCP", port=9080)]
    shard = dict(metadata=metadata, addressType="IPv4", endpoints=endpoints, ports=ports)
    return dict(expected=expected, observed=observed, context="dev", artifacts=artifacts,
                pods=history("PodList", pods), slices=history("EndpointSliceList", [shard]),
                up=matrix("up", addresses), requests=matrix(REQUESTS, addresses))


class Observer(unittest.TestCase):
    def setUp(self):
        self.data = capture()

    def test_replay_remains_stable_until_expiry(self):
        original = deepcopy(self.data)
        for now in (1001, 1001, 1060):
            self.assertEqual(observe(self.data, now), "PASS")
            self.assertEqual(self.data, original)
        self.assertEqual(observe(self.data, 1061), "HOLD")

    def test_each_slice_must_publish_the_payment_service_ports(self):
        slices = self.data["slices"]["listing"]["items"]
        first = slices[0]
        second = deepcopy(first)
        second["metadata"]["name"] = "payment-svc-b"
        second["endpoints"] = [first["endpoints"].pop()]
        slices.append(second)
        second["ports"].reverse()
        self.assertEqual(observe(self.data, 1001), "PASS")
        http, management = first["ports"]
        for ports in ([], [management], [http], [http, http], [http, management, http],
                      [http | dict(protocol="UDP"), management], [http | dict(port=9080), management],
                      [http | dict(port=8080.0), management], [http, management | dict(port=8080)]):
            with self.subTest(ports=ports):
                second["ports"] = ports
                self.assertEqual(observe(self.data, 1001), "HOLD")
        del second["ports"]
        self.assertEqual(observe(self.data, 1001), "HOLD")

    def test_incomplete_or_foreign_capture_holds(self):
        for key in self.data:
            with self.subTest(key=key):
                partial = self.data.copy()
                del partial[key]
                self.assertEqual(observe(partial, 1001), "HOLD")
        for change in (dict(context="prod"), dict(context=""), dict(extra=1)):
            self.assertEqual(observe(self.data | change, 1001), "HOLD")

    def test_watch_expiry_and_replacement_invalidate_the_window(self):
        for source in ("pods", "slices"):
            for change in (dict(start=821), dict(end=999), dict(events=[dict(type="ERROR", object=dict(code=410))]),
                           dict(events=[dict(type="MODIFIED", object=self.data[source]["listing"]["items"][0])])):
                with self.subTest(source=source, fields=list(change)):
                    self.assertEqual(observe(self.data | {source: self.data[source] | change}, 1001), "HOLD")

    def check_changes_hold(self, changes):
        for target, change in changes:
            with self.subTest(fields=list(change)), patch.dict(target, change):
                self.assertEqual(observe(self.data, 1001), "HOLD")

    def test_reused_address_and_drain_hold(self):
        pods = self.data["pods"]["listing"]["items"]
        shard = self.data["slices"]["listing"]["items"][0]
        first, last = shard["endpoints"]
        with patch.dict(pods[1]["status"], podIP=pods[0]["status"]["podIP"]), \
                patch.dict(last, addresses=first["addresses"]):
            self.assertEqual(observe(self.data, 1001), "HOLD")
        self.check_changes_hold([
            (last["targetRef"], dict(uid="reused")),
            (last["conditions"], dict(ready=False, terminating=True)),
            (shard, dict(endpoints=[first])),
            (pods[1]["metadata"], dict(namespace="prod")),
        ])

    def test_plan_index_and_running_digest_must_match(self):
        pod = self.data["pods"]["listing"]["items"][0]
        running = pod["status"]["containerStatuses"][0]
        self.check_changes_hold([
            (self.data["artifacts"]["baseline"], dict(digest="sha256:" + "e" * 64)),
            (pod["metadata"]["labels"], {"pod-template-hash": "other"}),
            (running, dict(imageID=IMAGE + "@" + self.data["expected"]["candidate"]["digest"])),
            (running, dict(restartCount=1)),
            (pod["spec"]["containers"][0], dict(image=IMAGE + ":dev")),
        ])

    def test_both_metrics_need_complete_coverage_on_each_replica(self):
        for source in ("up", "requests"):
            matrix_data = self.data[source]["data"]
            first, last = matrix_data["result"]
            values = last["values"]
            with self.subTest(source=source):
                self.check_changes_hold([
                    (matrix_data, dict(result=[])),
                    (matrix_data, dict(result=[first])),
                    (last, dict(values=values[:8] + values[9:])),
                    (last, dict(values=values[:8] + values[7:8] + values[9:])),
                    (last["metric"], dict(namespace="prod")),
                    (last, dict(values=values[:8] + [[900, "NaN"]] + values[9:])),
                ])

    def test_each_revision_needs_payment_traffic_inside_the_window(self):
        for idle in ((0,), (1,), (0, 1)):
            with self.subTest(idle=idle):
                data = capture()
                for index in idle:
                    for pair in data["requests"]["data"]["result"][index]["values"]:
                        pair[1] = "9000"
                self.assertEqual(observe(data, 1001), "HOLD")
                data["observed"]["report"]["baseline"]["financial_errors"] = 1
                self.assertEqual(observe(data, 1001), "STOP")

    def test_other_routes_and_methods_cannot_supply_payment_traffic(self):
        for change in (dict(method="GET"), dict(uri="/payment/status"),
                       dict(uri="/payment/checkout/sample-session/approve")):
            with self.subTest(change=change):
                data = capture()
                series = data["requests"]["data"]["result"]
                payment = deepcopy(series[1])
                series[1]["metric"].update(change)
                self.assertEqual(observe(data, 1001), "HOLD")
                series.append(payment)
                for pair in payment["values"]:
                    pair[1] = "0"
                self.assertEqual(observe(data, 1001), "HOLD")
                payment["values"][-1][1] = "1"
                self.assertEqual(observe(data, 1001), "PASS")

    def test_checkout_template_counts_on_either_or_both_revisions(self):
        series = self.data["requests"]["data"]["result"]
        for item in series:
            item["metric"]["uri"] = "/payment/checkout/{sessionId}/approve"
            self.assertEqual(observe(self.data, 1001), "PASS")

    def test_attempts_include_refusals_even_with_flat_successes(self):
        series = self.data["requests"]["data"]["result"]
        refusal = deepcopy(series[1])
        refusal["metric"].update(status="409", outcome="CLIENT_ERROR")
        for pair in series[1]["values"]:
            pair[1] = "300"
        series.append(refusal)
        self.assertEqual(observe(self.data, 1001), "PASS")

    def test_an_idle_replica_still_needs_coverage_but_its_cohort_can_be_active(self):
        pods = self.data["pods"]["listing"]["items"]
        endpoints = self.data["slices"]["listing"]["items"][0]["endpoints"]
        pod, endpoint = deepcopy(pods[1]), deepcopy(endpoints[1])
        for ref in (pod["metadata"], endpoint["targetRef"]):
            ref.update(name="candidate-two", uid="uid-two")
        ip = "10.0.0.3"
        pod["status"]["podIP"] = ip
        endpoint["addresses"] = [ip]
        pods.append(pod)
        endpoints.append(endpoint)
        self.data["up"]["data"]["result"].extend(matrix("up", [ip])["data"]["result"])
        idle, = matrix(REQUESTS, [ip])["data"]["result"]
        for pair in idle["values"]:
            pair[1] = "0"
        self.data["requests"]["data"]["result"].append(idle)
        self.assertEqual(observe(self.data, 1001), "PASS")
        idle["values"].pop()
        self.assertEqual(observe(self.data, 1001), "HOLD")

    def test_financial_error_overrides_failed_scrape(self):
        self.data["up"]["data"]["result"][0]["values"][4][1] = "0"
        self.assertEqual(observe(self.data, 1001), "HOLD")
        self.data["observed"]["report"]["candidate"]["financial_errors"] = 1
        self.assertEqual(observe(self.data, 1001), "STOP")

    def test_each_request_series_must_cover_the_same_scrapes_without_a_reset(self):
        series = self.data["requests"]["data"]["result"]
        other = deepcopy(series[0])
        other["metric"].update(status="503", outcome="SERVER_ERROR")
        series.append(other)
        self.assertEqual(observe(self.data, 1001), "PASS")
        other["values"][8][1] = "0"
        self.assertEqual(observe(self.data, 1001), "HOLD")
        other["values"].pop(8)
        self.assertEqual(observe(self.data, 1001), "HOLD")

    def test_command_bounds_input_rejects_duplicate_keys_and_never_echoes_input(self):
        valid = json.dumps(self.data).encode()
        duplicate = b'{"context":"foreign",' + valid[1:]
        limit = 4 * 1024 * 1024
        for raw, verdict, code in ((valid.ljust(limit), "PASS", 0), (valid.ljust(limit + 1), "HOLD", 2),
                                   (duplicate, "HOLD", 2), (b'{"private":"discard-me"', "HOLD", 2),
                                   (b"\xff", "HOLD", 2)):
            with self.subTest(size=len(raw)), patch("sys.stdin", TextIOWrapper(BytesIO(raw))), \
                    patch("sys.stdout", new_callable=StringIO) as output, \
                    patch("sys.stderr", new_callable=StringIO) as errors, patch("time.time", return_value=1001):
                self.assertEqual(main(), code)
                self.assertEqual(output.getvalue(), f"Dev replay only: {verdict}\n")
                self.assertEqual(errors.getvalue(), "")

    def test_conflicting_series_labels_and_malformed_list_counts_hold(self):
        for change in (dict(environment="prod"), dict(pod_uid="uid-candidate")):
            with self.subTest(change=change):
                data = capture()
                data["requests"]["data"]["result"][0]["metric"].update(change)
                self.assertEqual(observe(data, 1001), "HOLD")
        for remaining in (False, 0.0):
            with self.subTest(remaining=remaining):
                self.data["pods"]["listing"]["metadata"]["remainingItemCount"] = remaining
                self.assertEqual(observe(self.data, 1001), "HOLD")
