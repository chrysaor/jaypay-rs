import unittest
from copy import deepcopy

from runtime_inventory import evaluate


REPO = "registry.example.test/team/jaypay-rs-payment-service"
INDEX = "sha256:" + "a" * 64
AMD = "sha256:" + "b" * 64
ARM = "sha256:" + "c" * 64
OTHER = "sha256:" + "d" * 64


def running(name, repo, digest):
    return dict(name=name, imageID=repo + "@" + digest,
                state=dict(running=dict(startedAt="2026-12-26T00:00:00Z")))


def pod(uid, child):
    return dict(metadata=dict(namespace="dev", uid=uid),
                spec=dict(containers=[dict(name="payment", image=REPO + "@" + INDEX)]),
                status=dict(containerStatuses=[running("payment", REPO, child)]))


def fixture():
    image = dict(name=REPO, digest=INDEX, platforms=dict(amd64=AMD, arm64=ARM))
    page = dict(namespace="dev", kind="PodList", metadata=dict(resourceVersion="1"),
                items=[pod("pod-a", AMD), pod("pod-b", AMD), pod("pod-c", ARM)])
    return dict(environment="dev", namespaces=["dev"], pages=[page], approved="0.23.0",
                releases=[dict(version="0.23.0", images=[image])], third_party=[],
                descriptors=[dict(name=REPO, digest=AMD, platform="linux/amd64"),
                             dict(name=REPO, digest=ARM, platform="linux/arm64")],
                history_complete=True)


class RuntimeInventory(unittest.TestCase):
    def test_two_replicas_share_a_target_but_the_other_platform_needs_another(self):
        data = fixture()
        original = deepcopy(data)
        result = evaluate(data)
        self.assertTrue(result["complete"])
        self.assertEqual(result["observations"], 3)
        self.assertEqual(result["scan_targets"], 2)
        for field in ("unlisted", "unresolved", "unexpected", "ambiguous"):
            self.assertEqual(result[field], 0)
        self.assertEqual(evaluate(data), result)
        self.assertEqual(data, original)

    def test_two_release_matches_do_not_choose_a_policy_or_duplicate_targets(self):
        data = fixture()
        old = deepcopy(data["releases"][0])
        old["version"] = "0.22.0"
        old["images"][0].update(digest=OTHER, platforms=dict(amd64=AMD, arm64="sha256:" + "e" * 64))
        data["releases"].append(old)
        result = evaluate(data)
        self.assertEqual(result["ambiguous"], 2)
        self.assertEqual(result["unexpected"], 0)
        self.assertEqual(result["scan_targets"], 2)
        data["releases"].reverse()
        self.assertEqual(evaluate(data), result)

    def test_old_but_known_release_is_unexpected(self):
        data = fixture()
        current = data["releases"][0]
        current["version"] = "0.22.0"
        image = dict(name=REPO, digest=OTHER, platforms=dict(amd64="sha256:" + "e" * 64,
                                                          arm64="sha256:" + "f" * 64))
        data["releases"].append(dict(version=data["approved"], images=[image]))
        result = evaluate(data)
        self.assertEqual(result["unexpected"], 3)
        self.assertEqual(result["unlisted"], 0)

    def test_unknown_child_needs_complete_history_to_be_called_unlisted(self):
        data = fixture()
        item = data["pages"][0]["items"][-1]
        item["spec"]["containers"][0]["image"] = REPO + "@" + OTHER
        item["status"]["containerStatuses"][0]["imageID"] = REPO + "@" + OTHER
        data["descriptors"].append(dict(name=REPO, digest=OTHER, platform="linux/arm64"))
        result = evaluate(data)
        self.assertEqual(result["unlisted"], 1)
        self.assertEqual(result["scan_targets"], 1)
        data["history_complete"] = False
        result = evaluate(data)
        self.assertFalse(result["complete"])
        self.assertEqual(result["unlisted"], 0)

    def test_missing_or_unresolved_status_cannot_be_guessed_from_the_spec(self):
        for identity in (None, REPO + ":dev", AMD, REPO + "@" + INDEX, "outside.example.test/pay@" + AMD):
            with self.subTest(identity=identity):
                data = fixture()
                statuses = data["pages"][0]["items"][-1]["status"]["containerStatuses"]
                if identity is None:
                    statuses.clear()
                else:
                    statuses[0]["imageID"] = identity
                result = evaluate(data)
                self.assertFalse(result["complete"])
                self.assertEqual(result["unresolved"], 1)
                self.assertEqual(result["scan_targets"], 1)

    def test_missing_or_wrong_platform_evidence_is_a_gap(self):
        for platform in (None, "linux/amd64", "windows/arm64"):
            with self.subTest(platform=platform):
                data = fixture()
                if platform is None:
                    data["descriptors"].pop()
                else:
                    data["descriptors"][-1]["platform"] = platform
                result = evaluate(data)
                self.assertFalse(result["complete"])
                self.assertEqual(result["scan_targets"], 1)

    def test_partial_or_missing_namespace_cannot_claim_coverage(self):
        data = fixture()
        self.assertFalse(evaluate(data | dict(namespaces=["dev", "platform"]))["complete"])
        page = data["pages"][0]
        for field in (dict(remainingItemCount=1), {"continue": "next"}, dict(resourceVersion="")):
            with self.subTest(field=field):
                partial = page | dict(metadata=page["metadata"] | field)
                self.assertFalse(evaluate(data | dict(pages=[partial]))["complete"])

    def test_running_init_and_ephemeral_containers_share_third_party_target(self):
        data = fixture()
        repo = "registry.example.test/team/sidecar"
        descriptor = dict(name=repo, digest=OTHER, platform="linux/amd64")
        data["third_party"].append(descriptor)
        data["descriptors"].append(descriptor)
        item = data["pages"][0]["items"][0]
        for kind in ("init", "ephemeral"):
            item["spec"][kind + "Containers"] = [dict(name=kind, image=repo + "@" + OTHER)]
            item["status"][kind + "ContainerStatuses"] = [running(kind, repo, OTHER)]
        result = evaluate(data)
        self.assertEqual(result["observations"], 5)
        self.assertEqual(result["scan_targets"], 3)
        self.assertTrue(result["complete"])
        item["status"]["initContainerStatuses"][0]["state"] = dict(terminated=dict(exitCode=0))
        self.assertEqual(evaluate(data)["observations"], 4)

    def test_shared_child_keeps_the_declared_index_drift_visible(self):
        data = fixture()
        old = deepcopy(data["releases"][0])
        old["version"] = "0.22.0"
        old["images"][0].update(digest=OTHER, platforms=dict(amd64=AMD, arm64="sha256:" + "e" * 64))
        data["releases"].append(old)
        data["pages"][0]["items"][0]["spec"]["containers"][0]["image"] = REPO + "@" + OTHER
        result = evaluate(data)
        self.assertEqual(result["ambiguous"], 2)
        self.assertEqual(result["unexpected"], 1)

    def test_an_empty_snapshot_never_indicates_that_images_were_checked(self):
        data = fixture()
        data["pages"][0]["items"].clear()
        self.assertFalse(evaluate(data)["complete"])

    def test_conflicting_platforms_for_the_same_manifest_are_incomplete(self):
        data = fixture()
        old = deepcopy(data["releases"][0])
        old["version"] = "0.22.0"
        old["images"][0].update(digest=OTHER, platforms=dict(arm64=AMD, amd64="sha256:" + "e" * 64))
        data["releases"].append(old)
        self.assertFalse(evaluate(data)["complete"])

    def test_invalid_start_time_tag_and_conflicting_catalog_are_gaps(self):
        for field in ("time", "tag", "conflict"):
            with self.subTest(field=field):
                data = fixture()
                item = data["pages"][0]["items"][0]
                if field == "time":
                    item["status"]["containerStatuses"][0]["state"]["running"]["startedAt"] = "not-a-date"
                elif field == "tag":
                    item["spec"]["containers"][0]["image"] = REPO + ":not:valid"
                else:
                    data["third_party"].append(dict(name=REPO, digest=AMD, platform="linux/arm64"))
                self.assertFalse(evaluate(data)["complete"])

    def test_one_digest_cannot_change_type_or_platform_across_repositories(self):
        for repo, digest, platform in (("registry.example.test/other", INDEX, "linux/arm64"),
                                       ("registry.example.test/other", AMD, "linux/arm64"),
                                       (REPO, OTHER, "linux/arm64")):
            with self.subTest(repo=repo, digest=digest):
                data = fixture()
                record = dict(name=repo, digest=digest, platform=platform)
                data["third_party"].append(record)
                data["descriptors"].append(record)
                item = data["pages"][0]["items"][-1]
                item["spec"]["containers"][0]["image"] = repo + "@" + digest
                item["status"]["containerStatuses"][0]["imageID"] = repo + "@" + digest
                self.assertFalse(evaluate(data)["complete"])
