import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest

import release_candidate

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "release_candidate.py")


class Repository:
    def __init__(self, path):
        self.path = path
        self.git("init", "--quiet", "--initial-branch", "master")
        self.commit("base", "base")

    def git(self, *args):
        return subprocess.run(
            ["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *args],
            cwd=self.path, check=True, capture_output=True, text=True,
        ).stdout.strip()

    def commit(self, name, content):
        with open(os.path.join(self.path, name), "w", encoding="utf-8") as handle:
            handle.write(content)
        self.git("add", name)
        self.git("commit", "--quiet", "-m", f"change {name}")
        return self.git("rev-parse", "HEAD")

    def merge_release(self):
        self.git("checkout", "--quiet", "master")
        self.git("merge", "--quiet", "--no-ff", "-m", "Merge release", "release/1.2.3")
        merge = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/master", merge)
        return merge

    def resolve(self, ref_type, ref_name):
        result = subprocess.run(
            [sys.executable, SCRIPT, "resolve", ref_type, ref_name],
            cwd=self.path, capture_output=True, text=True,
        )
        outputs = dict(line.split("=", 1) for line in result.stdout.splitlines())
        return result.returncode, outputs, result.stderr


class ResolveTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Repository(directory.name)
        self.repo.git("checkout", "--quiet", "-b", "release/1.2.3")
        self.release_head = self.repo.commit("CHANGELOG.md", "1.2.3")

    def test_release_branch_publishes_a_candidate_named_after_its_commit(self):
        status, outputs, _ = self.repo.resolve("branch", "release/1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs, {"version": "1.2.3", "image-tag": f"1.2.3-rc.{self.release_head[:7]}"})

    def test_tag_on_the_merge_of_the_release_branch_publishes_the_candidate_of_its_release_head(self):
        merge = self.repo.merge_release()
        self.repo.git("checkout", "--quiet", merge)

        status, outputs, _ = self.repo.resolve("tag", "v1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs, {
            "version": "1.2.3",
            "image-tag": "v1.2.3",
            "candidate-tag": f"1.2.3-rc.{self.release_head[:7]}",
        })

    def test_tag_on_a_release_commit_that_master_fast_forwarded_to_publishes_its_own_candidate(self):
        self.repo.git("update-ref", "refs/remotes/origin/master", self.release_head)

        status, outputs, _ = self.repo.resolve("tag", "v1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs["candidate-tag"], f"1.2.3-rc.{self.release_head[:7]}")

    def test_tag_fails_when_master_holds_a_change_that_no_candidate_was_built_with(self):
        self.repo.git("checkout", "--quiet", "master")
        self.repo.commit("hotfix", "untested")
        merge = self.repo.merge_release()
        self.repo.git("checkout", "--quiet", merge)

        status, outputs, error = self.repo.resolve("tag", "v1.2.3")

        self.assertNotEqual(status, 0)
        self.assertNotIn("candidate-tag", outputs)
        self.assertIn(self.release_head[:7], error)

    def test_tag_fails_off_master(self):
        self.repo.git("update-ref", "refs/remotes/origin/master", self.repo.git("rev-parse", "master"))

        status, outputs, error = self.repo.resolve("tag", "v1.2.3")

        self.assertNotEqual(status, 0)
        self.assertEqual(outputs, {})
        self.assertIn("master", error)

    def test_refs_that_name_no_version_fail(self):
        for ref_type, ref_name in (("branch", "release/1.2"), ("branch", "develop"), ("tag", "1.2.3"), ("tag", "v1.2.3-rc.1")):
            with self.subTest(ref_name=ref_name):
                status, outputs, _ = self.repo.resolve(ref_type, ref_name)

                self.assertNotEqual(status, 0)
                self.assertEqual(outputs, {})


class FakeRegistry:
    def __init__(self, tags):
        self.tags = dict(tags)
        self.created = []

    def digest(self, ref):
        if ref not in self.tags:
            raise release_candidate.ReleaseError(f"{ref}: not found")
        return self.tags[ref]

    def platforms(self, ref):
        return {architecture: f"{ref.split('@')[1]}-{architecture}" for architecture in ("amd64", "arm64")}

    def tag(self, source, target):
        repository, digest = source.split("@")
        self.created.append(target)
        self.tags[target] = digest


class RebuildingRegistry(FakeRegistry):
    def tag(self, source, target):
        super().tag(source, target)
        self.tags[target] = "sha256:rebuilt"


class Provenance:
    def __init__(self, attested):
        self.attested = set(attested)
        self.asked = []

    def verify(self, repository, digest):
        self.asked.append(f"{repository}@{digest}")
        if digest not in self.attested:
            raise release_candidate.ReleaseError(f"{repository}@{digest} has no provenance")


class PromoteTest(unittest.TestCase):
    CANDIDATES = {
        "ghcr.io/test/jaypay-rs-money-service:1.2.3-rc.abcdef1": "sha256:money",
        "ghcr.io/test/jaypay-rs-frontend-web:1.2.3-rc.abcdef1": "sha256:web",
    }

    def promote(self, registry, provenance=None):
        with contextlib.redirect_stdout(io.StringIO()):
            release_candidate.promote(
                "ghcr.io/test", "1.2.3-rc.abcdef1", "v1.2.3", ["money-service", "frontend-web"], registry,
                provenance or Provenance(self.CANDIDATES.values()),
            )

    def test_the_tag_points_at_the_digest_of_the_candidate(self):
        registry = FakeRegistry(self.CANDIDATES)

        self.promote(registry)

        self.assertEqual(registry.tags["ghcr.io/test/jaypay-rs-money-service:v1.2.3"], "sha256:money")
        self.assertEqual(registry.tags["ghcr.io/test/jaypay-rs-frontend-web:v1.2.3"], "sha256:web")

    def test_a_missing_candidate_fails_before_any_image_gets_the_tag(self):
        registry = FakeRegistry({"ghcr.io/test/jaypay-rs-money-service:1.2.3-rc.abcdef1": "sha256:money"})

        with self.assertRaises(release_candidate.ReleaseError):
            self.promote(registry)

        self.assertEqual(registry.created, [])

    def test_the_provenance_of_every_candidate_is_verified_by_its_digest(self):
        provenance = Provenance(self.CANDIDATES.values())

        self.promote(FakeRegistry(self.CANDIDATES), provenance)

        self.assertEqual(provenance.asked, [
            "ghcr.io/test/jaypay-rs-money-service@sha256:money",
            "ghcr.io/test/jaypay-rs-frontend-web@sha256:web",
        ])

    def test_a_candidate_without_provenance_fails_before_any_image_gets_the_tag(self):
        registry = FakeRegistry(self.CANDIDATES)

        with self.assertRaises(release_candidate.ReleaseError):
            self.promote(registry, Provenance(["sha256:money"]))

        self.assertEqual(registry.created, [])

    def test_the_subjects_of_a_candidate_are_its_images_with_their_digests(self):
        subjects = release_candidate.subjects(
            "ghcr.io/test", "1.2.3-rc.abcdef1", ["money-service", "frontend-web"], FakeRegistry(self.CANDIDATES),
        )

        self.assertEqual(subjects, [
            {
                "image": "money-service", "name": "ghcr.io/test/jaypay-rs-money-service", "digest": "sha256:money",
                "platforms": {"amd64": "sha256:money-amd64", "arm64": "sha256:money-arm64"},
            },
            {
                "image": "frontend-web", "name": "ghcr.io/test/jaypay-rs-frontend-web", "digest": "sha256:web",
                "platforms": {"amd64": "sha256:web-amd64", "arm64": "sha256:web-arm64"},
            },
        ])


    def test_a_tag_that_lands_on_another_digest_fails(self):
        with self.assertRaises(release_candidate.ReleaseError):
            self.promote(RebuildingRegistry(self.CANDIDATES))


class PlatformsTest(unittest.TestCase):
    def test_the_platforms_of_an_image_list_are_its_images_and_not_what_is_attached_to_them(self):
        manifest = {"manifests": [
            {"digest": "sha256:a", "platform": {"architecture": "amd64", "os": "linux"}},
            {"digest": "sha256:b", "platform": {"architecture": "arm64", "os": "linux"}},
            {"digest": "sha256:c", "platform": {"architecture": "unknown", "os": "unknown"}},
        ]}

        self.assertEqual(release_candidate.platforms_of("x:1", manifest), {"amd64": "sha256:a", "arm64": "sha256:b"})

    def test_a_single_image_has_no_platforms_to_list(self):
        with self.assertRaises(release_candidate.ReleaseError):
            release_candidate.platforms_of("x:1", {"digest": "sha256:a"})


if __name__ == "__main__":
    unittest.main()
