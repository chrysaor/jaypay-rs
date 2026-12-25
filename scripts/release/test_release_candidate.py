import os
import subprocess
import sys
import tempfile
import unittest
import unittest.mock

import release_candidate

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "release_candidate.py")


class Repository:
    def __init__(self, path):
        self.path = path
        self.git("init", "--quiet", "--initial-branch", "main")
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

    def push(self, branch):
        self.git("update-ref", f"refs/remotes/origin/{branch}", branch)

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
        self.repo.push("release/1.2.3")

    def test_release_branch_publishes_a_candidate_named_after_its_commit(self):
        status, outputs, _ = self.repo.resolve("branch", "release/1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs, {"version": "1.2.3", "image-tag": f"1.2.3-rc.{self.release_head[:7]}"})

    def test_a_release_branch_builds_no_candidate_once_its_version_is_tagged(self):
        self.repo.git("tag", "v1.2.3")

        status, outputs, error = self.repo.resolve("branch", "release/1.2.3")

        self.assertNotEqual(status, 0)
        self.assertEqual(outputs, {})
        self.assertIn("v1.2.3", error)

    def test_tag_on_the_tip_of_its_release_branch_is_accepted(self):
        status, outputs, _ = self.repo.resolve("tag", "v1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs, {"version": "1.2.3", "image-tag": "v1.2.3"})

    def test_a_tag_with_a_message_is_read_as_the_commit_it_is_on(self):
        self.repo.git("tag", "-a", "v1.2.3", "-m", "v1.2.3")

        status, outputs, error = self.repo.resolve("tag", "v1.2.3")

        self.assertEqual(status, 0, error)
        self.assertEqual(outputs["image-tag"], "v1.2.3")

    def test_tag_on_a_tip_that_merged_a_backport_is_accepted(self):
        self.repo.git("checkout", "--quiet", "-b", "backport/1.2.3-7")
        self.repo.commit("fix", "backport")
        self.repo.git("checkout", "--quiet", "release/1.2.3")
        self.repo.git("merge", "--quiet", "--no-ff", "-m", "Merge backport", "backport/1.2.3-7")
        self.repo.push("release/1.2.3")

        status, outputs, _ = self.repo.resolve("tag", "v1.2.3")

        self.assertEqual(status, 0)
        self.assertEqual(outputs["image-tag"], "v1.2.3")

    def test_tag_on_a_commit_that_is_not_the_tip_of_its_release_branch_fails(self):
        self.repo.commit("fix", "backport")
        self.repo.push("release/1.2.3")
        self.repo.git("checkout", "--quiet", self.release_head)

        status, outputs, error = self.repo.resolve("tag", "v1.2.3")

        self.assertNotEqual(status, 0)
        self.assertEqual(outputs, {})
        self.assertIn(self.release_head, error)

    def test_tag_on_main_or_of_another_version_fails(self):
        self.repo.git("checkout", "--quiet", "main")
        self.repo.push("main")
        for ref_name in ("v1.2.3", "v1.2.4"):
            with self.subTest(ref_name=ref_name):
                status, outputs, error = self.repo.resolve("tag", ref_name)

                self.assertNotEqual(status, 0)
                self.assertEqual(outputs, {})
                self.assertIn(f"release/{ref_name[1:]}", error)

    def test_refs_that_name_no_version_fail(self):
        for ref_type, ref_name in (("branch", "release/1.2"), ("branch", "main"), ("tag", "1.2.3"), ("tag", "v1.2.3-rc.1")):
            with self.subTest(ref_name=ref_name):
                status, outputs, _ = self.repo.resolve(ref_type, ref_name)

                self.assertNotEqual(status, 0)
                self.assertEqual(outputs, {})


class FakeRegistry:
    def __init__(self, tags):
        self.tags = dict(tags)

    def digest(self, ref):
        if ref not in self.tags:
            raise release_candidate.ReleaseError(f"{ref}: not found")
        return self.tags[ref]

    def platforms(self, ref):
        return {architecture: f"{ref.split('@')[1]}-{architecture}" for architecture in ("amd64", "arm64")}


class SubjectsTest(unittest.TestCase):
    CANDIDATES = {
        "ghcr.io/test/jaypay-rs-money-service:1.2.3-rc.abcdef1": "sha256:money",
        "ghcr.io/test/jaypay-rs-frontend-web:1.2.3-rc.abcdef1": "sha256:web",
    }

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


class AttestationsTest(unittest.TestCase):
    COMMIT = "abcdef1" + "0" * 33

    def verify(self, returncode):
        attestations = release_candidate.Attestations("test/jaypay", "1.2.3", self.COMMIT)
        result = subprocess.CompletedProcess([], returncode, "", "expected SourceRepositoryRef to be another")
        with unittest.mock.patch.object(subprocess, "run", return_value=result) as run:
            attestations.verify("ghcr.io/test/jaypay-rs-money-service", "sha256:money")
        return run.call_args.args[0]

    def test_an_image_is_accepted_from_the_release_branch_and_the_commit_of_its_candidate_only(self):
        command = self.verify(0)

        self.assertEqual(command[command.index("--source-ref") + 1], "refs/heads/release/1.2.3")
        self.assertEqual(command[command.index("--source-digest") + 1], self.COMMIT)
        self.assertEqual(command[command.index("--signer-workflow") + 1], "test/jaypay/.github/workflows/release.yml")

    def test_an_image_that_another_branch_or_commit_built_fails(self):
        with self.assertRaisesRegex(release_candidate.ReleaseError, "release/1.2.3"):
            self.verify(1)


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
