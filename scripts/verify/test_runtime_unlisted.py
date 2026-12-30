from copy import deepcopy
import unittest
from unittest.mock import patch

from runtime_unlisted import classify
from test_runtime_inventory import AMD, ARM, INDEX, OTHER, REPO


NEW = "registry.example.test/team/new"
PLATFORM = "linux/arm64"


def inputs(repo=NEW):
    slot = dict(batch="A", scope="primary", origins=["registry.example.test"],
                release_complete=True, dependency_complete=True, releases=[(REPO, ARM, PLATFORM)],
                dependencies=[], indexes={(REPO, INDEX, PLATFORM): ARM},
                release_revision="r1", dependency_revision="d1")
    scope = dict(repository="example/repo", environment="dev", cluster="cluster-1", namespace="dev-1")
    slot.update(scope, observations_complete=True)
    identity = dict(uid="pod-runtime", kind="containers", name="payment", containerID="containerd://" + "f" * 64)
    reference = repo + "@" + OTHER
    observation = dict(identity, running=True, image=reference, imageID=reference)
    proof = dict(identity, **scope, repo=repo, child=OTHER, platform=PLATFORM, config=AMD, runtime_config=AMD,
                 scope="primary", batch="A", release_revision="r1", dependency_revision="d1")
    return slot, [observation], [proof]


class Unlisted(unittest.TestCase):
    def rejected(self, *args):
        records, gaps = classify(*args)
        self.assertEqual(records, [])
        self.assertTrue(gaps)

    def test_new_origin_and_known_origin_need_no_pull(self):
        with patch("socket.socket.connect", side_effect=AssertionError), patch("subprocess.Popen", side_effect=AssertionError):
            for repo in (NEW, REPO):
                with self.subTest(repo=repo):
                    args = inputs(repo)
                    before = deepcopy(args)
                    records, gaps = classify(*args)
                    self.assertEqual(args, before)
                    self.assertEqual(len(records), 1)
                    self.assertEqual(records[0]["uid"], "pod-runtime")
                    self.assertFalse(gaps)

    def test_same_digest_in_other_repository_does_not_make_this_image_listed(self):
        slot, observations, proofs = inputs()
        slot["dependencies"] = [("registry.example.test/team/other", OTHER, PLATFORM)]
        records, gaps = classify(slot, observations, proofs)
        self.assertEqual(len(records), 1)
        self.assertFalse(gaps)
        slot["origins"] = ["registry.example.test.invalid"]
        self.rejected(slot, observations, proofs)

    def test_both_catalogs_must_be_complete(self):
        for key in ("release_complete", "dependency_complete"):
            with self.subTest(key=key):
                slot, observations, proofs = inputs()
                slot[key] = False
                self.rejected(slot, observations, proofs)

    def test_instance_and_catalog_proof_cannot_be_reused(self):
        for changes in (dict(uid="other"), dict(name="sidecar"), dict(kind="initContainers"),
                        dict(containerID="containerd://" + "0" * 64), dict(config=ARM), dict(runtime_config=ARM),
                        dict(child=INDEX), dict(platform="unknown"), dict(repo=REPO), dict(batch="B"),
                        dict(scope="other"), dict(release_revision="r2"), dict(dependency_revision="d2")):
            with self.subTest(field=next(iter(changes))):
                slot, observations, proofs = inputs()
                proofs[0].update(changes)
                self.rejected(slot, observations, proofs)

    def test_spec_status_and_child_proof_must_agree(self):
        for changes in (dict(image=NEW + ":stable"), dict(image=NEW + "@" + INDEX),
                        dict(image=REPO + "@" + OTHER), dict(imageID=NEW + "@" + INDEX),
                        dict(inventory=["forged"])):
            with self.subTest(changes=changes):
                slot, observations, proofs = inputs()
                observations[0].update(changes)
                self.rejected(slot, observations, proofs)

    def test_replicas_share_a_target_and_conflicts_preserve_independent_observations(self):
        slot, observations, proofs = inputs()
        replica = dict(uid="replica", containerID="containerd://" + "e" * 64)
        observations.append(dict(observations[0], **replica))
        records, gaps = classify(slot, observations, proofs)
        self.assertTrue(gaps)
        self.assertEqual([row["uid"] for row in records], ["pod-runtime"])
        proofs.append(dict(proofs[0], **replica))
        paired, gaps = classify(slot, observations, proofs)
        self.assertFalse(gaps)
        self.assertCountEqual([row["uid"] for row in paired], ["pod-runtime", "replica"])
        self.assertEqual(paired[0]["target"], paired[1]["target"])
        conflict = dict(observations[1], imageID=NEW + "@" + ARM)
        for rows in ([conflict, *observations], [*observations, conflict]):
            accepted, gaps = classify(slot, rows, proofs)
            self.assertTrue(gaps)
            self.assertEqual(accepted, records)

    def test_disputed_platform_cannot_be_chosen_by_arrival_order(self):
        slot, observations, proofs = inputs()
        changed = dict(proofs[0], platform="linux/amd64")
        for rows in ([changed, *proofs], [*proofs, changed]):
            self.rejected(slot, observations, rows)

    def test_approved_index_maps_only_to_its_listed_child(self):
        slot, observations, proofs = inputs(REPO)
        observations[0].update(image=REPO + "@" + INDEX, imageID=REPO + "@" + ARM)
        proofs[0]["child"] = ARM
        self.assertEqual(classify(slot, observations, proofs), ([], []))
        observations[0]["imageID"] = REPO + "@" + OTHER
        proofs[0]["child"] = OTHER
        self.rejected(slot, observations, proofs)

    def test_known_index_cannot_be_a_child_in_another_repository(self):
        slot, observations, proofs = inputs()
        observations[0].update(image=NEW + "@" + INDEX, imageID=NEW + "@" + INDEX)
        proofs[0]["child"] = INDEX
        self.rejected(slot, observations, proofs)

    def test_docker_aliases_share_a_canonical_dependency(self):
        canonical = "docker.io/library/example"
        slot, observations, proofs = inputs(canonical)
        slot["origins"] = ["docker.io"]
        observations[0]["image"] = "index.docker.io/library/example@" + OTHER
        records, gaps = classify(slot, observations, proofs)
        self.assertEqual([row["target"] for row in records], [canonical + "@" + OTHER + "/" + PLATFORM])
        self.assertFalse(gaps)
        slot["dependencies"].append(("docker.io/example", OTHER, PLATFORM))
        self.assertEqual(classify(slot, observations, proofs), ([], []))

    def test_config_must_not_be_a_known_manifest(self):
        for config in (OTHER, ARM, INDEX):
            with self.subTest(config=config):
                slot, observations, proofs = inputs()
                proofs[0].update(config=config, runtime_config=config)
                self.rejected(slot, observations, proofs)

    def test_conflicting_replicas_cannot_establish_a_platform(self):
        slot, observations, proofs = inputs()
        replica = dict(uid="replica", containerID="containerd://" + "e" * 64)
        observations.append(dict(observations[0], **replica))
        proofs.append(dict(proofs[0], **replica, platform="linux/amd64"))
        self.rejected(slot, observations, proofs)

    def test_repeated_rows_do_not_add_private_observations(self):
        slot, observations, proofs = inputs()
        records, gaps = classify(slot, observations * 2, proofs * 2)
        self.assertFalse(gaps)
        self.assertEqual(len(records), 1)

    def test_incarnation_and_running_proof_are_required(self):
        for key in ("repository", "cluster", "namespace", "environment"):
            slot, observations, proofs = inputs()
            slot[key] = "replacement"
            self.rejected(slot, observations, proofs)
        slot, observations, proofs = inputs()
        self.rejected(dict(slot, observations_complete=False), observations, proofs)
        self.rejected(slot, [dict(observations[0], running=False)], proofs)

    def test_container_instance_must_be_unique_both_ways(self):
        slot, observations, proofs = inputs()
        for diff in (dict(uid="another"), dict(containerID="containerd://" + "e" * 64)):
            self.rejected(slot, observations + [dict(observations[0], **diff)], proofs + [dict(proofs[0], **diff)])

    def test_config_is_not_another_observed_child(self):
        slot, observations, proofs = inputs()
        replica = dict(uid="replica", containerID="containerd://" + "e" * 64)
        ref = NEW + "@" + AMD
        observations.append(dict(observations[0], **replica, image=ref, imageID=ref))
        config = "sha256:" + "f" * 64
        proofs.append(dict(proofs[0], **replica, child=AMD, config=config, runtime_config=config))
        self.rejected(slot, observations, proofs)

    def test_changed_config_changes_the_private_proof(self):
        slot, observations, proofs = inputs()
        original, _ = classify(slot, observations, proofs)
        config = "sha256:" + "f" * 64
        proofs[0].update(config=config, runtime_config=config)
        changed, _ = classify(slot, observations, proofs)
        self.assertNotEqual(original, changed)

    def test_every_duplicate_must_be_running(self):
        slot, observations, proofs = inputs()
        invalid = dict(observations[0], running=1)
        for rows in ([invalid, *observations], [*observations, invalid]):
            self.rejected(slot, rows, proofs)
