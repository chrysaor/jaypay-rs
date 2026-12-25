import copy
import hashlib
import json
import pathlib
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import release_candidate
import release_manifest
import release_publication
from promotion import Missing

COMMIT = "abcdef1" + "0" * 33
REGISTRY = "ghcr.io/test"
REPOSITORY = "test/jaypay"


def digest(text):
    return "sha256:" + hashlib.sha256(text.encode()).hexdigest()


def manifest_of(*names):
    return {
        "version": "1.2.3", "commit": COMMIT, "run": 7, "attempt": 1,
        "images": [{"name": name, "digest": digest(name),
                    "platforms": {arch: digest(name + arch) for arch in ("amd64", "arm64")}} for name in names],
        "charts": [{"name": "service", "digest": digest("chart")}],
    }


class ManifestTest(unittest.TestCase):
    def test_a_list_is_read_back_as_it_was_written(self):
        manifest = manifest_of("money-service", "frontend-web")

        self.assertEqual(release_manifest.parse(release_manifest.text(manifest), "1.2.3", COMMIT), manifest)

    def test_a_list_of_another_version_commit_or_shape_is_refused(self):
        changes = {
            "version": lambda m: m.update(version="1.2.4"),
            "commit": lambda m: m.update(commit="f" * 40),
            "digest": lambda m: m["images"][0].update(digest="sha256:short"),
            "platform": lambda m: m["images"][0]["platforms"].pop("arm64"),
            "twice": lambda m: m["images"].append(m["images"][0]),
            "none": lambda m: m.update(images=[]),
            "missing": lambda m: m.pop("charts"),
        }
        for name, change in changes.items():
            manifest = copy.deepcopy(manifest_of("money-service"))
            change(manifest)
            with self.subTest(name=name), self.assertRaises(release_candidate.ReleaseError):
                release_manifest.parse(json.dumps(manifest), "1.2.3", COMMIT)

    def test_text_that_is_no_list_is_refused(self):
        for text in ("", "[]", "null", "{"):
            with self.subTest(text=text), self.assertRaises(release_candidate.ReleaseError):
                release_manifest.parse(text, "1.2.3", COMMIT)


class ApprovalTest(unittest.TestCase):
    HASH = "a" * 64

    def api(self, message, kind="tag", commit=COMMIT, target="commit"):
        answers = {
            f"repos/{REPOSITORY}/git/ref/tags/v1.2.3": {"object": {"type": kind, "sha": "7" * 40}},
            f"repos/{REPOSITORY}/git/tags/{'7' * 40}": {"message": message, "object": {"type": target, "sha": commit}},
        }
        return answers.__getitem__

    def approved(self, *args, **kwargs):
        return release_publication.approved_hash(self.api(*args, **kwargs), REPOSITORY, "v1.2.3", COMMIT)

    def test_the_tag_names_the_list_the_owner_approved(self):
        self.assertEqual(self.approved(f"v1.2.3\n\nrelease-manifest sha256:{self.HASH}\n"), self.HASH)

    def test_a_tag_without_exactly_one_list_or_on_another_commit_is_refused(self):
        line = f"release-manifest sha256:{self.HASH}"
        for args, kwargs in (
            (("v1.2.3",), {}),
            ((f"{line}\n{line}",), {}),
            ((line + "0",), {}),
            ((line,), {"kind": "commit"}),
            ((line,), {"commit": "f" * 40}),
            ((line,), {"target": "tree"}),
        ):
            with self.subTest(args=args, kwargs=kwargs), self.assertRaises(release_candidate.ReleaseError):
                self.approved(*args, **kwargs)


class FetchTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = pathlib.Path(directory.name)
        self.written = release_manifest.text(manifest_of("money-service"))

    def fetch(self, approved, text=None, passed=None):
        def download(*command):
            self.command = command
            (self.folder / release_manifest.NAME).write_text(text or self.written)

        message = f"release-manifest sha256:{hashlib.sha256(approved.encode()).hexdigest()}"
        github = SimpleNamespace(repository=REPOSITORY, api=ApprovalTest().api(message))
        with (patch.object(release_publication, "run", download),
              patch.object(release_publication.release_gate, "passed", passed or (lambda api, workflow, branch, commit: {"id": 7}))):
            return release_publication.fetch_approved(github, "v1.2.3", COMMIT, self.folder)

    def test_the_list_of_the_candidate_run_is_fetched_when_it_is_the_approved_one(self):
        path = self.fetch(self.written)

        self.assertEqual(path.read_text(), self.written)
        self.assertIn("7", self.command)

    def test_a_list_other_than_the_approved_one_is_refused(self):
        with self.assertRaisesRegex(release_candidate.ReleaseError, "the owner approved"):
            self.fetch(self.written, text=release_manifest.text(manifest_of("frontend-web")))

    def test_an_approved_list_of_another_commit_is_refused(self):
        other = release_manifest.text({**manifest_of("money-service"), "commit": "f" * 40})

        with self.assertRaises(release_candidate.ReleaseError):
            self.fetch(other, text=other)

    def test_nothing_is_fetched_before_every_workflow_of_the_candidate_passed(self):
        for missing in ("ci.yml", "security.yml", "release.yml"):
            self.command = None
            with self.subTest(missing=missing), self.assertRaisesRegex(release_candidate.ReleaseError, missing):
                self.fetch(self.written, passed=lambda api, workflow, branch, commit: None if workflow == missing else {"id": 7})
            self.assertIsNone(self.command)


class FakeImages:
    def __init__(self, tags=None, lands_on=None):
        self.tags = dict(tags or {})
        self.created = []
        self.lands_on = lands_on

    def existing(self, ref):
        return self.tags.get(ref)

    def tag(self, source, target):
        self.created.append(target)
        self.tags[target] = self.lands_on or source.split("@")[1]


class FakeAttestations:
    def __init__(self, without=()):
        self.without = set(without)
        self.asked = []

    def verify(self, repository, subject, predicate=release_candidate.Attestations.PROVENANCE):
        self.asked.append((repository.rsplit("/", 1)[1], subject, predicate))
        if (subject, predicate) in self.without:
            raise release_candidate.ReleaseError(f"{subject} has no {predicate}")


class PromoteTest(unittest.TestCase):
    NAMES = ("money-service", "frontend-web")
    MONEY = f"{REGISTRY}/jaypay-rs-money-service:v1.2.3"
    WEB = f"{REGISTRY}/jaypay-rs-frontend-web:v1.2.3"

    def promote(self, images, attestations=None, names=NAMES):
        with patch("builtins.print"):
            release_publication.promote(REGISTRY, "v1.2.3", manifest_of(*self.NAMES), names, images, attestations or FakeAttestations(), sleep=lambda seconds: None)

    def test_each_image_gets_the_tag_at_the_digest_of_the_list(self):
        images = FakeImages()

        self.promote(images)

        self.assertEqual(images.tags, {self.MONEY: digest("money-service"), self.WEB: digest("frontend-web")})

    def test_a_run_after_an_interruption_writes_only_what_is_missing(self):
        images = FakeImages({self.MONEY: digest("money-service")})

        self.promote(images)

        self.assertEqual(images.created, [self.WEB])

    def test_a_tag_that_names_another_image_stops_before_any_write(self):
        images = FakeImages({self.WEB: digest("other")})

        with self.assertRaisesRegex(release_candidate.ReleaseError, "frontend-web"):
            self.promote(images)

        self.assertEqual(images.created, [])

    def test_the_provenance_of_each_image_and_both_lists_of_each_platform_are_checked_before_any_write(self):
        for subject, predicate in (
            (digest("frontend-web"), release_candidate.Attestations.PROVENANCE),
            (digest("frontend-webarm64"), release_publication.SBOMS[0]),
            (digest("money-serviceamd64"), release_publication.SBOMS[1]),
        ):
            images = FakeImages()
            with self.subTest(predicate=predicate), self.assertRaises(release_candidate.ReleaseError):
                self.promote(images, FakeAttestations([(subject, predicate)]))
            self.assertEqual(images.created, [])

    def test_every_attestation_is_asked_for(self):
        attestations = FakeAttestations()

        self.promote(FakeImages(), attestations)

        self.assertEqual(len(attestations.asked), 2 * (1 + 2 * 2))

    def test_an_attestation_that_could_not_be_read_once_is_asked_for_again(self):
        attestations = FakeAttestations()
        failed = []

        def verify(*check):
            if not failed:
                failed.append(check)
                raise release_candidate.ReleaseError("the verifier did not start")

        attestations.verify = verify
        images = FakeImages()

        self.promote(images, attestations)

        self.assertEqual(len(images.created), 2)

    def test_a_list_that_lacks_an_image_of_the_repository_is_refused(self):
        images = FakeImages()

        with self.assertRaisesRegex(release_candidate.ReleaseError, "banking-service"):
            self.promote(images, names=(*self.NAMES, "banking-service"))

        self.assertEqual(images.created, [])

    def test_a_tag_that_lands_on_another_digest_fails(self):
        with self.assertRaises(release_candidate.ReleaseError):
            self.promote(FakeImages(lands_on=digest("rebuilt")))


class FakeReleases:
    def __init__(self, release=None, stops_after=None):
        self.release = release
        self.stops_after = stops_after
        self.calls = []

    def _did(self, name):
        self.calls.append(name)
        if self.stops_after == name:
            raise release_candidate.ReleaseError(f"stopped after {name}")

    def find(self, tag):
        return [copy.deepcopy(self.release)] if self.release else []

    def create_draft(self, tag, notes):
        self.release = {"draft": True, "immutable": False, "assets": []}
        self._did("create")

    def attach(self, tag, path):
        name = pathlib.Path(path).name
        content = "sha256:" + hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()
        self.release["assets"] = [a for a in self.release["assets"] if a["name"] != name] + [{"name": name, "digest": content, "state": "uploaded"}]
        self._did("attach")

    def publish(self, tag):
        self.release.update(draft=False, immutable=True)
        self._did("publish")

    def verify(self, tag, path):
        self._did("verify")


class FindTest(unittest.TestCase):
    DRAFT = {"id": 5, "tag_name": "v1.2.3", "draft": True}

    def find(self, listed, viewed):
        answers = {f"repos/{REPOSITORY}/releases?per_page=100": listed, f"repos/{REPOSITORY}/releases/5": self.DRAFT}
        github = SimpleNamespace(repository=REPOSITORY, api=answers.__getitem__)
        with patch.object(release_publication.subprocess, "run", return_value=viewed):
            return release_publication.Releases(github).find("v1.2.3")

    def test_a_draft_that_the_list_does_not_show_yet_is_found(self):
        viewed = SimpleNamespace(returncode=0, stdout='{"databaseId": 5}', stderr="")

        self.assertEqual(self.find([], viewed), [self.DRAFT])

    def test_a_tag_without_a_release_is_told_apart_from_an_answer_that_failed(self):
        self.assertEqual(self.find([], SimpleNamespace(returncode=1, stdout="", stderr="release not found\n")), [])
        with self.assertRaises(release_candidate.ReleaseError):
            self.find([], SimpleNamespace(returncode=1, stdout="", stderr="HTTP 503"))


class PublishTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = pathlib.Path(directory.name) / release_manifest.NAME
        self.path.write_text(release_manifest.text(manifest_of("money-service")))
        self.asset = {"name": release_manifest.NAME, "state": "uploaded",
                      "digest": "sha256:" + hashlib.sha256(self.path.read_bytes()).hexdigest()}

    def publish(self, releases):
        with patch("builtins.print"):
            release_publication.publish(releases, "v1.2.3", "notes.md", self.path)

    def test_the_list_is_attached_to_a_draft_before_it_is_published(self):
        releases = FakeReleases()

        self.publish(releases)

        self.assertEqual(releases.calls, ["create", "attach", "publish", "verify"])

    def test_a_run_that_stopped_anywhere_is_finished_by_the_next(self):
        for stop in ("create", "attach", "publish"):
            with self.subTest(stop=stop):
                releases = FakeReleases(stops_after=stop)
                with self.assertRaises(release_candidate.ReleaseError):
                    self.publish(releases)
                releases.stops_after, releases.calls = None, []

                self.publish(releases)

                self.assertFalse(releases.release["draft"])
                self.assertEqual(releases.release["assets"], [self.asset])
                self.assertNotIn("create", releases.calls)

    def test_a_draft_with_an_upload_that_broke_off_gets_the_list_again(self):
        releases = FakeReleases({"draft": True, "immutable": False, "assets": [{**self.asset, "state": "starter", "digest": None}]})

        self.publish(releases)

        self.assertEqual(releases.calls, ["attach", "publish", "verify"])

    def test_a_published_release_with_the_same_list_is_left_alone(self):
        releases = FakeReleases({"draft": False, "immutable": True, "assets": [self.asset]})

        self.publish(releases)

        self.assertEqual(releases.calls, ["verify"])

    def test_a_published_release_with_no_or_another_list_stops(self):
        for assets in ([], [{**self.asset, "digest": digest("other")}]):
            releases = FakeReleases({"draft": False, "immutable": True, "assets": assets})
            with self.subTest(assets=assets), self.assertRaises(release_candidate.ReleaseError):
                self.publish(releases)
            self.assertEqual(releases.calls, [])

    def test_a_file_nobody_approved_stops_the_publication(self):
        releases = FakeReleases({"draft": True, "immutable": False, "assets": [{**self.asset, "name": "other.bin"}]})

        with self.assertRaisesRegex(release_candidate.ReleaseError, "other.bin"):
            self.publish(releases)

        self.assertEqual(releases.calls, [])

    def test_two_releases_of_one_tag_stop_the_publication(self):
        releases = FakeReleases()
        releases.find = lambda tag: [{"draft": True}, {"draft": True}]

        with self.assertRaises(release_candidate.ReleaseError):
            self.publish(releases)

    def test_a_release_that_is_not_locked_is_published_and_named(self):
        releases = FakeReleases()
        releases.publish = lambda tag: releases.release.update(draft=False, immutable=False)
        with patch("builtins.print") as printed:
            release_publication.publish(releases, "v1.2.3", "notes.md", self.path)

        self.assertIn("is not immutable", str(printed.call_args_list))
        self.assertNotIn("verify", releases.calls)


class BuildTest(unittest.TestCase):
    class Registry:
        def __init__(self, charts):
            self.charts = charts

        def manifest(self, repository, reference):
            name = repository.rsplit("-rs-", 1)[1]
            platforms = [{"digest": digest(name + arch), "platform": {"os": "linux", "architecture": arch}} for arch in ("amd64", "arm64")]
            return digest(name), json.dumps({"manifests": platforms}).encode()

        def chart(self, name, tag):
            return digest("chart") if name in self.charts and tag == "1.2.3-rc.abcdef1" else None

    def build(self, charts):
        return release_publication.build(REGISTRY, "1.2.3", COMMIT, 7, 1, ["money-service"], ["service"],
                                         release_publication.Images(self.Registry(charts)))

    def test_the_list_of_a_candidate_names_its_images_with_their_platforms_and_its_charts(self):
        self.assertEqual(self.build(["service"]), manifest_of("money-service"))

    def test_a_candidate_without_one_of_its_charts_has_no_list(self):
        with self.assertRaisesRegex(release_candidate.ReleaseError, "service"):
            self.build([])


class ExistingTest(unittest.TestCase):
    class Registry:
        def __init__(self, answer):
            self.answer = answer

        def manifest(self, repository, tag):
            if isinstance(self.answer, Exception):
                raise self.answer
            return self.answer, b"{}"

    def test_a_missing_tag_is_told_apart_from_a_registry_that_does_not_answer(self):
        self.assertEqual(release_publication.Images(self.Registry("sha256:a")).existing("ghcr.io/test/x:v1.2.3"), "sha256:a")
        self.assertIsNone(release_publication.Images(self.Registry(Missing("404"))).existing("ghcr.io/test/x:v1.2.3"))
        with self.assertRaises(OSError):
            release_publication.Images(self.Registry(OSError("no route"))).existing("ghcr.io/test/x:v1.2.3")


if __name__ == "__main__":
    unittest.main()
