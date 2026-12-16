import io
import json
import os
import secrets
import tempfile
import unittest
import urllib.parse

import top_up_retirement as subject

MONEY = "http://money:8080"
WALLET = "http://wallet:8080"
MONEY_QUERY = "http://money-query:8080"
CLOSED_AT = "2026-12-01T10:00:00Z"
DIGEST = "sha256:" + "a" * 64
OTHER_DIGEST = "sha256:" + "b" * 64
RETIRED = "0193d5a0-0000-7000-8000-000000000572"


def notice(message_id):
    return {
        "messageId": message_id,
        "requestId": f"request-{message_id}",
        "membershipId": "7",
        "amount": "700",
        "rechargedAt": "2026-11-30T10:00:00Z",
    }


def applied(message_id):
    return {"messageId": message_id, "state": "APPLIED", "appliedAt": "2026-11-30T10:00:01Z", "parked": False}


class World:
    def __init__(self):
        self.admission_closed_at = CLOSED_AT
        self.drain = {"version": 2, "drained": True, "running": 0}
        self.record = None
        self.safe_now = False
        self.notices = [notice("m-1"), notice("m-2")]
        self.digest = None
        self.messages = {"m-1": applied("m-1"), "m-2": applied("m-2")}
        self.waiting = []
        self.parked = []
        self.certification = None
        self.failing = {}
        self.unanswered = set()
        self.asked = []

    def fetch(self, url, headers):
        self.asked.append((url, headers))
        parsed = urllib.parse.urlparse(url)
        path = parsed.path
        if path in self.unanswered:
            raise subject.Refused(f"{url} did not answer: timed out")
        if path in self.failing:
            return self.failing[path], b'{"error":"UNAVAILABLE"}'
        query = urllib.parse.parse_qs(parsed.query)
        if path == "/money/top-up-retirement":
            return 200, json.dumps({
                "retired": self.record is not None,
                "safeNow": self.safe_now,
                "admissionClosedAt": self.admission_closed_at,
                "record": self.record,
                "drain": self.drain,
            }).encode()
        if path == "/money/top-up-retirement/notices":
            digest = self.digest or subject.notice_set_digest(self.notices)
            return 200, json.dumps({"count": len(self.notices), "digest": digest, "notices": self.notices}).encode()
        if path.startswith("/money/query/messages/"):
            message_id = urllib.parse.unquote(path.rsplit("/", 1)[1])
            answer = self.messages.get(message_id, {"messageId": message_id, "state": "UNKNOWN", "parked": False})
            return 200, json.dumps(answer).encode()
        if path == "/money/query/recharges-waiting-for-address":
            return 200, json.dumps(self.page(self.waiting, "recharges", query)).encode()
        if path == "/money/query/parked-records":
            return 200, json.dumps(self.page(self.parked, "records", query)).encode()
        if path == "/wallet/handover-comparisons":
            return 200, json.dumps({"comparisons": [], "certification": self.certification}).encode()
        return 404, b"{}"

    @staticmethod
    def page(items, name, query):
        start = int(query.get("after", ["0"])[0])
        return {name: items[start:start + 1], "nextAfter": str(start + 1) if start + 1 < len(items) else None}


def run(world, mode, *extra):
    out, err = io.StringIO(), io.StringIO()
    argv = [mode, "--staff", "kim", "--money", MONEY, "--wallet", WALLET, "--money-query", MONEY_QUERY, *extra]
    code = subject.main(argv, fetch=world.fetch, out=out, err=err)
    return code, out.getvalue(), err.getvalue()


def pod(service, image_id=None, ready=True, terminating=False):
    metadata = {"name": f"{service}-1", "labels": {"app.kubernetes.io/name": service}}
    if terminating:
        metadata["deletionTimestamp"] = "2026-12-01T10:00:00Z"
    return {
        "metadata": metadata,
        "status": {"containerStatuses": [{
            "name": service,
            "ready": ready,
            "imageID": f"registry/{service}@{image_id or DIGEST}",
        }]},
    }


def deployment(service, updated=2):
    return {
        "metadata": {"name": service, "generation": 3},
        "spec": {"replicas": 2},
        "status": {"observedGeneration": 3, "updatedReplicas": updated, "readyReplicas": 2, "replicas": 2},
    }


class NoticesTest(unittest.TestCase):
    def test_every_notice_applied_gives_the_count_and_both_digests(self):
        world = World()
        code, out, err = run(world, "notices")
        self.assertEqual(code, 0, err)
        found = json.loads(out)
        self.assertEqual(found["noticesExpected"], 2)
        self.assertEqual(found["noticeSetDigest"], subject.notice_set_digest(world.notices))
        self.assertRegex(found["noticeEvidenceDigest"], "^[0-9a-f]{64}$")
        self.assertTrue(all(headers["X-JayPay-Staff"] == "kim" for _, headers in world.asked))

    def test_the_empty_set_of_notices_passes_with_the_fixed_digest(self):
        world = World()
        world.notices, world.messages = [], {}
        code, out, err = run(world, "notices")
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out)["noticeSetDigest"], subject.notice_set_digest([]))

    def test_an_evidence_digest_changes_with_the_evidence(self):
        world = World()
        first = json.loads(run(world, "notices")[1])["noticeEvidenceDigest"]
        world.messages["m-2"] = {"messageId": "m-2", "state": "WAITING_APPLIED", "addedTo": "Seoul", "parked": False}
        second = json.loads(run(world, "notices")[1])["noticeEvidenceDigest"]
        self.assertNotEqual(first, second)

    def test_a_notice_counted_already_passes_only_with_the_receipt_that_corroborates_it(self):
        world = World()
        world.messages["m-1"] = {
            "messageId": "m-1", "state": "CLOSED", "closedCode": "ALREADY_COUNTED", "corroborated": True, "parked": False,
        }
        self.assertEqual(run(world, "notices")[0], 0)
        world.messages["m-1"]["corroborated"] = False
        code, _, err = run(world, "notices")
        self.assertEqual(code, 1)
        self.assertIn("m-1", err)

    def test_a_notice_unknown_waiting_closed_by_a_person_or_parked_fails(self):
        for answer in (
            {"state": "UNKNOWN", "parked": False},
            {"state": "WAITING", "parked": False},
            {"state": "CLOSED", "closedCode": "OTHER", "corroborated": True, "parked": False},
            {"state": "APPLIED", "appliedAt": "2026-11-30T10:00:01Z", "parked": True},
            {"state": "SOMETHING_NEW", "parked": False},
        ):
            with self.subTest(answer=answer):
                world = World()
                world.messages["m-2"] = {"messageId": "m-2", **answer}
                code, out, err = run(world, "notices")
                self.assertEqual(code, 1, out)
                self.assertIn("m-2", err)
                self.assertEqual(out, "")

    def test_an_answer_for_another_message_fails(self):
        world = World()
        world.messages["m-1"] = applied("m-9")
        code, _, err = run(world, "notices")
        self.assertEqual(code, 1)
        self.assertIn("m-9", err)

    def test_a_list_whose_digest_or_count_does_not_match_its_notices_fails(self):
        world = World()
        world.digest = "0" * 64
        self.assertEqual(run(world, "notices")[0], 1)

    def test_notices_read_while_top_ups_are_admitted_fail(self):
        world = World()
        world.admission_closed_at = None
        code, _, err = run(world, "notices")
        self.assertEqual(code, 1)
        self.assertIn("admits", err)

    def test_a_service_that_fails_does_not_answer_or_answers_no_json_fails(self):
        for change in (
            lambda world: world.failing.update({"/money/top-up-retirement/notices": 503}),
            lambda world: world.failing.update({"/money/query/messages/m-1": 503}),
            lambda world: world.unanswered.add("/money/query/messages/m-2"),
            lambda world: world.unanswered.add("/money/top-up-retirement"),
        ):
            world = World()
            change(world)
            code, out, err = run(world, "notices")
            self.assertEqual(code, 1, out)
            self.assertTrue(err)

    def test_a_recharge_from_before_the_admission_closed_that_still_waits_or_is_parked_fails(self):
        world = World()
        world.waiting = [
            {"messageId": "n-1", "rechargingRequestId": "new", "rechargedAt": "2026-12-02T10:00:00.123Z"},
            {"messageId": "o-1", "rechargingRequestId": "old", "rechargedAt": "2026-11-29T10:00:00.123Z"},
        ]
        code, _, err = run(world, "notices")
        self.assertEqual(code, 1)
        self.assertIn("old", err)
        self.assertNotIn("new", err)

        world = World()
        world.parked = [
            {"topic": "t", "partition": 0, "offset": 1, "value": json.dumps({"rechargedAt": "2026-12-02T10:00:00Z"})},
        ]
        self.assertEqual(run(world, "notices")[0], 0)
        world.parked.append({"topic": "t", "partition": 0, "offset": 2, "value": "not json"})
        code, _, err = run(world, "notices")
        self.assertEqual(code, 1)
        self.assertIn("t/0/2", err)

    def test_the_digests_are_those_money_service_computes(self):
        notices = [{**notice(m), "requestId": "r", "rechargedAt": "2026-12-01T10:00:00Z"} for m in ("b", "a")]
        self.assertEqual(
            subject.notice_set_digest(notices),
            "98938a59ce634415ba950d6111b16195e10ab1d8808cd9e94c915e08ac1abf45",
        )
        self.assertEqual(
            subject.notice_set_digest([]),
            "1eba745cc84d5fee0c6465016ef2f0a02990243ed4448b8f9cb1a55112976b5c",
        )


class BeforePostTest(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)

    def files(self, pods, deployments):
        names = []
        for name, kept in (("pods.json", pods), ("deployments.json", deployments)):
            file_name = os.path.join(self.folder.name, name)
            with open(file_name, "w", encoding="utf-8") as written:
                json.dump({"items": kept}, written)
            names.append(file_name)
        images = [arg for service in subject.SERVICES for arg in ("--image", f"{service}={DIGEST}")]
        return ["--pods", names[0], "--deployments", names[1], *images]

    def check(self, world, pods=None, deployments=None):
        pods = pods if pods is not None else [pod(service) for service in subject.SERVICES]
        deployments = deployments if deployments is not None else [deployment(s) for s in subject.SERVICES]
        return run(world, "before-post", *self.files(pods, deployments))

    def test_a_drained_money_service_on_the_expected_images_may_be_retired(self):
        code, out, err = self.check(World())
        self.assertEqual(code, 0, err)
        self.assertFalse(json.loads(out)["retired"])

    def test_work_left_or_admission_open_stops_it(self):
        world = World()
        world.drain = {"version": 2, "drained": False, "running": 1}
        self.assertEqual(self.check(world)[0], 1)
        world = World()
        world.drain = {"version": 1, "drained": True}
        self.assertEqual(self.check(world)[0], 1)
        world = World()
        world.admission_closed_at = None
        self.assertEqual(self.check(world)[0], 1)

    def test_an_older_image_a_terminating_or_unready_pod_or_a_rollout_stops_it(self):
        services = subject.SERVICES
        for pods, deployments in (
            ([pod(services[0], OTHER_DIGEST), pod(services[1]), pod(services[2])], None),
            ([pod(services[0]), pod(services[1], terminating=True), pod(services[2])], None),
            ([pod(services[0]), pod(services[1]), pod(services[2], ready=False)], None),
            ([pod(services[0]), pod(services[1])], None),
            (None, [deployment(services[0], updated=1), deployment(services[1]), deployment(services[2])]),
        ):
            code, out, err = self.check(World(), pods, deployments)
            self.assertEqual(code, 1, out)
            self.assertTrue(err)

    def test_a_wallet_service_that_does_not_answer_stops_it(self):
        world = World()
        world.failing["/wallet/handover-comparisons"] = 503
        self.assertEqual(self.check(world)[0], 1)

    def test_a_missing_or_malformed_digest_is_refused(self):
        world = World()
        code, _, err = run(world, "before-post", "--pods", "p", "--deployments", "d", "--image", "money-service=latest")
        self.assertEqual(code, 1)
        self.assertIn("money-service=latest", err)


class BeforeRemovalTest(unittest.TestCase):
    def retired(self):
        world = World()
        world.record = {"retirementId": RETIRED}
        world.safe_now = True
        world.certification = {"retirementId": RETIRED, "finalComparisonId": 9, "certifiedAt": CLOSED_AT}
        return world

    def test_a_retirement_wallet_service_certified_its_copy_against_may_go_on(self):
        code, out, err = run(self.retired(), "before-removal")
        self.assertEqual(code, 0, err)
        self.assertEqual(json.loads(out), {"retirementId": RETIRED, "finalComparisonId": 9})

    def test_no_retirement_work_again_another_id_or_no_certification_stops_it(self):
        for change in (
            lambda world: setattr(world, "record", None),
            lambda world: setattr(world, "safe_now", False),
            lambda world: setattr(world, "certification", None),
            lambda world: world.certification.update({"retirementId": "0193d5a0-0000-7000-8000-000000000573"}),
            lambda world: world.failing.update({"/wallet/handover-comparisons": 503}),
        ):
            world = self.retired()
            change(world)
            code, out, err = run(world, "before-removal")
            self.assertEqual(code, 1, out)
            self.assertTrue(err)


class SignedInTest(unittest.TestCase):
    def signed_in_file(self, text):
        kept = tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False)
        kept.write(text)
        kept.close()
        self.addCleanup(os.unlink, kept.name)
        return kept.name

    def run_signed_in(self, world, file_name):
        out, err = io.StringIO(), io.StringIO()
        argv = ["notices", "--signed-in", file_name, "--money", MONEY, "--money-query", MONEY_QUERY]
        return subject.main(argv, fetch=world.fetch, out=out, err=err), err.getvalue()

    def test_a_signed_in_staff_member_is_sent_as_the_bearer_the_gateway_reads(self):
        world = World()
        access = secrets.token_hex(16)
        code, _ = self.run_signed_in(world, self.signed_in_file(access + "\n"))
        self.assertEqual(code, 0)
        self.assertTrue(world.asked)
        for _, headers in world.asked:
            self.assertEqual(headers["Authorization"], "Bearer " + access)
            self.assertNotIn("X-JayPay-Staff", headers)

    def test_the_answer_of_the_sign_in_is_read_for_its_access(self):
        world = World()
        access = secrets.token_hex(16)
        answer = json.dumps({"access_token": access, "refresh_token": secrets.token_hex(16), "expires_in": 300})
        code, _ = self.run_signed_in(world, self.signed_in_file(answer))
        self.assertEqual(code, 0)
        self.assertEqual({headers["Authorization"] for _, headers in world.asked}, {"Bearer " + access})

    def test_an_answer_of_the_sign_in_without_an_access_is_refused(self):
        for answer in ('{"error": "invalid_grant"}', '{"access_token": ""}', "[1]"):
            world = World()
            code, err = self.run_signed_in(world, self.signed_in_file(answer))
            self.assertEqual(code, 1)
            self.assertIn("--signed-in", err)
            self.assertEqual(world.asked, [])

    def test_an_empty_or_missing_file_of_the_signed_in_staff_member_is_refused(self):
        for file_name in (self.signed_in_file("\n"), os.path.join(tempfile.gettempdir(), secrets.token_hex(8))):
            world = World()
            code, err = self.run_signed_in(world, file_name)
            self.assertEqual(code, 1)
            self.assertIn("--signed-in", err)
            self.assertEqual(world.asked, [])

    def test_the_staff_member_is_named_one_way_only(self):
        both = ["notices", "--staff", "kim", "--signed-in", self.signed_in_file(secrets.token_hex(16))]
        for argv in (both, ["notices", "--money", MONEY]):
            with self.assertRaises(SystemExit):
                subject.main(argv, fetch=World().fetch, out=io.StringIO(), err=io.StringIO())


if __name__ == "__main__":
    unittest.main()
