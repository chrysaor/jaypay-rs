import hashlib
import json
import unittest
from copy import deepcopy

from runtime_reports import evaluate
from test_runtime_inventory import AMD, ARM, INDEX, REPO, fixture, pod
from test_runtime_reports import NOW, scan


def manifest(config, layer):
    return json.dumps(dict(
        schemaVersion=2, mediaType="application/vnd.oci.image.manifest.v1+json",
        config=dict(mediaType="application/vnd.oci.image.config.v1+json", size=123, digest=config),
        layers=[dict(mediaType="application/vnd.oci.image.layer.v1.tar+gzip", size=456, digest=layer)]))


def digest(text):
    return "sha256:" + hashlib.sha256(text.encode()).hexdigest()


def docker_manifest(config, layer):
    return json.dumps(dict(
        schemaVersion=2, mediaType="application/vnd.docker.distribution.manifest.v2+json",
        config=dict(mediaType="application/vnd.docker.container.image.v1+json", size=123, digest=config),
        layers=[dict(mediaType="application/vnd.docker.image.rootfs.diff.tar.gzip", size=456, digest=layer)]))


def sample(amd_config=AMD, render=manifest):
    manifests = [render(amd_config, digest("amd")), render(ARM, digest("arm"))]
    amd, arm = map(digest, manifests)
    instance = pod("pod-runtime", INDEX)
    container = "containerd://" + "f" * 64
    instance["status"]["containerStatuses"][0]["containerID"] = container
    identity = dict(uid="pod-runtime", kind="containers", name="payment", containerID=container, config=ARM)
    report = scan(arm, "arm64")
    report["report"]["Metadata"].update(ImageID=ARM, RepoDigests=[REPO + "@" + arm])
    data = dict(fixture(), daily=[], reports=[report], identities=[identity], manifests=manifests)
    data["releases"][0]["images"][0]["platforms"] = dict(amd64=amd, arm64=arm)
    data["descriptors"][0]["digest"] = amd
    data["descriptors"][1]["digest"] = arm
    data["pages"][0]["items"] = [instance]
    return data


def compare(data):
    return evaluate(data, NOW, json.dumps({"exceptions": []}), "0.76.2")


class RuntimeIdentity(unittest.TestCase):
    def test_index_or_child_pin_with_runtime_config(self):
        data = sample()
        for pin in (INDEX, data["reports"][0]["digest"]):
            with self.subTest(pin=pin):
                data["pages"][0]["items"][0]["spec"]["containers"][0]["image"] = REPO + "@" + pin
                original = deepcopy(data)
                result = compare(data)
                self.assertTrue(result["complete"], result)
                self.assertEqual(result["scan_targets"], 1)
                self.assertEqual(compare(data), result)
                self.assertEqual(data, original)
                self.assertTrue(all(type(value) in (int, bool) for value in result.values()))

    def test_stale_missing_or_duplicate_identity(self):
        for change in (dict(uid="other"), dict(kind="initContainers"), dict(name="other"),
                       dict(containerID="containerd://" + "a" * 64), dict(config=AMD), dict(config=INDEX)):
            with self.subTest(field=next(iter(change))):
                data = sample()
                data["identities"][0].update(change)
                self.assertFalse(compare(data)["complete"])
        for field in ("identities", "manifests"):
            data = sample()
            data[field].append(deepcopy(data[field][0]))
            self.assertFalse(compare(data)["complete"])
            del data[field]
            self.assertFalse(compare(data)["complete"])

    def test_proof_is_per_instance_while_scan_can_be_shared(self):
        data = sample()
        pods = data["pages"][0]["items"]
        replica = deepcopy(pods[0])
        replica["metadata"]["uid"] = "replica"
        container = "containerd://" + "e" * 64
        replica["status"]["containerStatuses"][0]["containerID"] = container
        pods.append(replica)
        self.assertFalse(compare(data)["complete"])
        data["identities"].append(dict(data["identities"][0], uid="replica", containerID=container))
        result = compare(data)
        self.assertTrue(result["complete"], result)
        self.assertEqual(result["observations"], 2)
        self.assertEqual(result["scan_targets"], 1)

    def test_raw_bytes_and_unique_config_across_both_children_are_required(self):
        self.assertFalse(compare(sample(amd_config=ARM))["complete"])
        for index in (0, 1):
            data = sample()
            data["manifests"][index] += " "
            self.assertFalse(compare(data)["complete"])
            data["manifests"].pop(index)
            self.assertFalse(compare(data)["complete"])

    def test_spec_pin_must_agree_with_runtime_child(self):
        data = sample()
        spec = data["pages"][0]["items"][0]["spec"]["containers"][0]
        for image in (REPO + "@" + data["descriptors"][0]["digest"], REPO + ":latest", "other/repo@" + INDEX):
            spec["image"] = image
            self.assertFalse(compare(data)["complete"])

    def test_scanner_requires_config_and_child_digest_on_resolved_index(self):
        for field, wrong in (("ImageID", AMD), ("RepoDigests", [REPO + "@" + INDEX])):
            data = sample()
            metadata = data["reports"][0]["report"]["Metadata"]
            metadata[field] = wrong
            self.assertFalse(compare(data)["complete"])
            del metadata[field]
            self.assertFalse(compare(data)["complete"])

    def test_conflicting_proof_cannot_hide_behind_direct_child_status(self):
        data = sample()
        status = data["pages"][0]["items"][0]["status"]["containerStatuses"][0]
        status["imageID"] = REPO + "@" + data["reports"][0]["digest"]
        data["identities"][0]["config"] = AMD
        self.assertFalse(compare(data)["complete"])

    def test_reused_container_id_cannot_prove_two_instances(self):
        data = sample()
        pods = data["pages"][0]["items"]
        replica = deepcopy(pods[0])
        replica["metadata"]["uid"] = "replica"
        pods.append(replica)
        data["identities"].append(dict(data["identities"][0], uid="replica"))
        self.assertFalse(compare(data)["complete"])

    def test_two_platforms_share_an_index_but_require_separate_reports(self):
        data = sample()
        pods = data["pages"][0]["items"]
        replica = deepcopy(pods[0])
        replica["metadata"]["uid"] = "amd"
        container = "containerd://" + "e" * 64
        replica["status"]["containerStatuses"][0]["containerID"] = container
        pods.append(replica)
        data["identities"].append(dict(data["identities"][0], uid="amd", containerID=container, config=AMD))
        self.assertFalse(compare(data)["complete"])
        child = data["descriptors"][0]["digest"]
        report = scan(child, "amd64")
        report["report"]["Metadata"].update(ImageID=AMD, RepoDigests=[REPO + "@" + child])
        data["reports"].append(report)
        result = compare(data)
        self.assertTrue(result["complete"], result)
        self.assertEqual(result["scan_targets"], 2)

    def test_docker_schema_two_requires_matching_descriptor_types(self):
        result = compare(sample(render=docker_manifest))
        self.assertTrue(result["complete"], result)
        self.assertEqual(result["scan_targets"], 1)

    def test_mixed_descriptor_types_fail_even_with_matching_hashes(self):
        for base, other in ((manifest, docker_manifest), (docker_manifest, manifest)):
            for field in ("config", "layers"):
                def mixed(config, layer):
                    raw = json.loads(base(config, layer))
                    raw[field] = json.loads(other(config, layer))[field]
                    return json.dumps(raw)

                with self.subTest(base=base.__name__, field=field):
                    self.assertFalse(compare(sample(render=mixed))["complete"])

    def test_status_index_must_be_approved_even_with_a_shared_child(self):
        data = sample()
        old = deepcopy(data["releases"][0])
        old["version"] = "0.22.0"
        old_index = digest("previous index")
        old["images"][0]["digest"] = old_index
        data["releases"].append(old)
        instance = data["pages"][0]["items"][0]
        instance["status"]["containerStatuses"][0]["imageID"] = REPO + "@" + old_index
        instance["spec"]["containers"][0]["image"] = REPO + "@" + data["reports"][0]["digest"]
        self.assertFalse(compare(data)["complete"])

    def test_scanner_cannot_claim_sibling_digest_even_under_another_repository(self):
        for repo in (REPO, "mirror.example.test/team/payment"):
            with self.subTest(repo=repo):
                data = sample()
                sibling = data["descriptors"][0]["digest"]
                data["reports"][0]["report"]["Metadata"]["RepoDigests"].append(repo + "@" + sibling)
                self.assertFalse(compare(data)["complete"])

    def test_scanner_can_include_the_parent_index_with_the_resolved_child(self):
        data = sample()
        data["reports"][0]["report"]["Metadata"]["RepoDigests"].append(REPO + "@" + INDEX)
        self.assertTrue(compare(data)["complete"])
