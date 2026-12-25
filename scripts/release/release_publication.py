#!/usr/bin/env python3
import hashlib
import json
import pathlib
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

import release_candidate
import release_gate
import release_manifest
from promotion import GitHub, Missing, PromotionError, Registry
from release_candidate import ReleaseError

APPROVED = re.compile(r"^release-manifest sha256:([0-9a-f]{64})$", re.MULTILINE)
SBOMS = ("https://cyclonedx.org/bom", "https://spdx.dev/Document/v2.3")
ARTIFACT = "release-manifest"


def sha256(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def run(*command):
    result = subprocess.run(command, capture_output=True, text=True)
    if result.returncode != 0:
        raise ReleaseError(f"{' '.join(command[:4])}: {result.stderr.strip()}")
    return result.stdout


class Images:
    def __init__(self, registry):
        self.registry = registry

    def digest(self, ref):
        repository, _, tag = ref.rpartition(":")
        return self.registry.manifest(repository, tag)[0]

    def platforms(self, ref):
        repository, _, digest = ref.partition("@")
        return release_candidate.platforms_of(ref, json.loads(self.registry.manifest(repository, digest)[1]))

    def existing(self, ref):
        try:
            return self.digest(ref)
        except Missing:
            return None

    def tag(self, source, target):
        run("docker", "buildx", "imagetools", "create", "--tag", target, source)


class Releases:
    def __init__(self, github):
        self.github = github
        self.repository = github.repository

    def find(self, tag):
        found = self.github.api(f"repos/{self.repository}/releases?per_page=100")
        return [release for release in found if release["tag_name"] == tag] or self.unlisted(tag)

    def unlisted(self, tag):
        viewed = subprocess.run(["gh", "release", "view", tag, "--repo", self.repository, "--json", "databaseId"], capture_output=True, text=True)
        if viewed.returncode == 0:
            return [self.github.api(f"repos/{self.repository}/releases/{json.loads(viewed.stdout)['databaseId']}")]
        if viewed.stderr.strip() == "release not found":
            return []
        raise ReleaseError(f"cannot tell whether {tag} has a release: {viewed.stderr.strip()}")

    def create_draft(self, tag, notes):
        run("gh", "release", "create", tag, "--repo", self.repository, "--draft", "--verify-tag", "--title", tag, "--notes-file", str(notes))

    def attach(self, tag, path):
        run("gh", "release", "upload", tag, str(path), "--repo", self.repository, "--clobber")

    def publish(self, tag):
        run("gh", "release", "edit", tag, "--repo", self.repository, "--draft=false")

    def verify(self, tag, path):
        run("gh", "release", "verify", tag, "--repo", self.repository)
        run("gh", "release", "verify-asset", tag, str(path), "--repo", self.repository)


def build(registry, version, commit, run_id, attempt, images, charts, read):
    tag = release_candidate.candidate_tag(version, commit)
    found = {name: read.registry.chart(name, tag) for name in charts}
    lost = sorted(name for name, digest in found.items() if digest is None)
    if lost:
        raise ReleaseError(f"no chart of version {tag} is published for {', '.join(lost)}")
    manifest = {
        "version": version, "commit": commit, "run": run_id, "attempt": attempt,
        "images": [{"name": subject["image"], "digest": subject["digest"], "platforms": subject["platforms"]}
                   for subject in release_candidate.subjects(registry, tag, images, read)],
        "charts": [{"name": name, "digest": digest} for name, digest in found.items()],
    }
    return release_manifest.parse(release_manifest.text(manifest), version, commit)


def approved_hash(api, repository, tag, commit):
    ref = api(f"repos/{repository}/git/ref/tags/{tag}")["object"]
    if ref["type"] != "tag":
        raise ReleaseError(f"{tag} is no annotated tag, so it does not say which list of images the owner approved")
    annotated = api(f"repos/{repository}/git/tags/{ref['sha']}")
    target = annotated["object"]
    if (target["type"], target["sha"]) != ("commit", commit):
        raise ReleaseError(f"{tag} is on the {target['type']} {target['sha']}, not on the commit {commit}")
    named = APPROVED.findall(annotated["message"])
    if len(named) != 1:
        raise ReleaseError(f"the message of {tag} has {len(named)} lines 'release-manifest sha256:<hash>', not one")
    return named[0]


def candidate_run(github, branch, commit):
    def api(path):
        return github.api(f"repos/{github.repository}/{path}")
    passed = {workflow: release_gate.passed(api, workflow, branch, commit) for workflow in release_gate.REQUIRED | release_gate.CANDIDATE}
    missing = [workflow for workflow, found in passed.items() if not found]
    if missing:
        raise ReleaseError(f"{', '.join(missing)} did not finish for {branch} at {commit}")
    return passed["release.yml"]


def fetch_approved(github, tag, commit, folder):
    version = release_candidate.version_of(tag, "v")
    approved = approved_hash(github.api, github.repository, tag, commit)
    found = candidate_run(github, f"release/{version}", commit)
    run("gh", "run", "download", str(found["id"]), "--repo", github.repository, "--name", ARTIFACT, "--dir", str(folder))
    path = pathlib.Path(folder) / release_manifest.NAME
    if sha256(path) != approved:
        raise ReleaseError(f"{path.name} of run {found['id']} is sha256:{sha256(path)}, and the owner approved sha256:{approved}")
    release_manifest.parse(path.read_text(), version, commit)
    return path


def verify_attestation(attestations, check, sleep, attempts=3):
    for attempt in range(1, attempts + 1):
        try:
            return attestations.verify(*check)
        except ReleaseError:
            if attempt == attempts:
                raise
            sleep(5 * attempt)


def promote(registry, tag, manifest, names, images, attestations, sleep=time.sleep):
    digests = release_manifest.digests(manifest)
    if set(digests) != set(names):
        raise ReleaseError(f"{release_manifest.NAME} and this repository differ in {', '.join(sorted(set(digests) ^ set(names)))}")
    targets = {name: f"{registry}/jaypay-rs-{name}" for name in digests}
    checks = [(targets[name], digest, release_candidate.Attestations.PROVENANCE) for name, digest in digests.items()]
    checks += [(targets[image["name"]], digest, predicate) for image in manifest["images"]
               for digest in image["platforms"].values() for predicate in SBOMS]
    with ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(lambda check: verify_attestation(attestations, check, sleep), checks))
    missing = []
    for name, digest in digests.items():
        present = images.existing(f"{targets[name]}:{tag}")
        if present is None:
            missing.append(name)
        elif present != digest:
            raise ReleaseError(f"{targets[name]}:{tag} is {present} already, not {digest}")
    for name in missing:
        images.tag(f"{targets[name]}@{digests[name]}", f"{targets[name]}:{tag}")
    for name, digest in digests.items():
        published = images.existing(f"{targets[name]}:{tag}")
        if published != digest:
            raise ReleaseError(f"{targets[name]}:{tag} is {published}, not {digest}")
        print(f"{targets[name]}:{tag} is {digest}")


def one_release(releases, tag):
    found = releases.find(tag)
    if len(found) > 1:
        raise ReleaseError(f"{len(found)} releases are of {tag}, and nothing says which one is meant")
    return found[0] if found else None


def holds(release, path):
    others = [asset["name"] for asset in release["assets"] if asset["name"] != path.name]
    if others:
        raise ReleaseError(f"the release holds files that nobody approved: {', '.join(others)}")
    return any(asset["state"] == "uploaded" and asset["digest"] == f"sha256:{sha256(path)}" for asset in release["assets"])


def publish(releases, tag, notes, path):
    path = pathlib.Path(path)
    release = one_release(releases, tag)
    if release is None:
        releases.create_draft(tag, notes)
        release = one_release(releases, tag)
        if release is None:
            raise ReleaseError(f"the draft of {tag} is not listed yet")
    if release["draft"]:
        if not holds(release, path):
            releases.attach(tag, path)
            if not holds(one_release(releases, tag), path):
                raise ReleaseError(f"the draft of {tag} does not hold {path.name} as it was approved")
        releases.publish(tag)
        release = one_release(releases, tag)
    if release["draft"] or not holds(release, path):
        raise ReleaseError(f"the release {tag} is not published with {path.name} as it was approved")
    if release["immutable"]:
        releases.verify(tag, path)
        print(f"{tag} is published, immutable and holds {path.name}")
    else:
        print(f"::warning::{tag} is published and is not immutable, so its files and its tag can still change")


def publish_with_retries(releases, tag, notes, path, sleep=time.sleep, delays=(15, 30, 60, 120)):
    for delay in (*delays, None):
        try:
            return publish(releases, tag, notes, path)
        except (ReleaseError, PromotionError) as error:
            if delay is None:
                raise
            print(f"{error}. Trying again in {delay} seconds.", file=sys.stderr)
            sleep(delay)


def main(argv):
    command, *args = argv or [""]
    commit = release_candidate.git("rev-parse", "HEAD")
    try:
        if command == "build" and len(args) > 6 and "--charts" in args:
            registry, version, run_id, attempt, output, *names = args
            split = names.index("--charts")
            manifest = build(registry, version, commit, int(run_id), int(attempt), names[:split], names[split + 1:],
                             Images(Registry(registry)))
            pathlib.Path(output).parent.mkdir(parents=True, exist_ok=True)
            pathlib.Path(output).write_text(release_manifest.text(manifest))
            print(f"release-manifest sha256:{sha256(output)}")
        elif command == "approved" and len(args) == 3:
            repository, tag, folder = args
            print(fetch_approved(GitHub(repository), tag, commit, folder))
        elif command == "promote" and len(args) > 4:
            registry, repository, tag, path, *names = args
            version = release_candidate.version_of(tag, "v")
            manifest = release_manifest.parse(pathlib.Path(path).read_text(), version, commit)
            promote(registry, tag, manifest, names, Images(Registry(registry)), release_candidate.Attestations(repository, version, commit))
        elif command == "publish" and len(args) == 4:
            repository, tag, notes, path = args
            publish_with_retries(Releases(GitHub(repository)), tag, notes, path)
        else:
            print("usage: release_publication.py build <registry> <version> <run> <attempt> <output> <image>... --charts <chart>...\n"
                  "       release_publication.py approved <source repository> <tag> <folder>\n"
                  "       release_publication.py promote <registry> <source repository> <tag> <list> <image>...\n"
                  "       release_publication.py publish <source repository> <tag> <notes> <list>", file=sys.stderr)
            return 2
    except (ReleaseError, PromotionError, release_gate.GateError) as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
