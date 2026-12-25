#!/usr/bin/env python3
import json
import re
import subprocess
import sys

VERSION = re.compile(r"[0-9]+\.[0-9]+\.[0-9]+")


class ReleaseError(Exception):
    pass


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, text=True).stdout.strip()


def candidate_tag(version, commit):
    return f"{version}-rc.{commit[:7]}"


def version_of(ref_name, prefix):
    version = ref_name.removeprefix(prefix)
    if not ref_name.startswith(prefix) or not VERSION.fullmatch(version):
        raise ReleaseError(f"{ref_name} is neither vX.Y.Z nor release/X.Y.Z")
    return version


def release_tip(version):
    tip = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", f"refs/remotes/origin/release/{version}^{{commit}}"],
        capture_output=True, text=True,
    ).stdout.strip()
    if not tip:
        raise ReleaseError(f"release/{version} is not on origin, so nothing says which candidate v{version} publishes")
    return tip


def resolve(ref_type, ref_name):
    head = git("rev-parse", "HEAD")
    if ref_type != "tag":
        version = version_of(ref_name, "release/")
        if git("tag", "--list", f"v{version}"):
            raise ReleaseError(f"v{version} is tagged, so release/{version} builds no candidate any more. A correction is a new version")
        return {"version": version, "image-tag": candidate_tag(version, head)}
    version = version_of(ref_name, "v")
    tip = release_tip(version)
    if tip != head:
        raise ReleaseError(f"{ref_name} points at {head}, and the tip of release/{version} is {tip}")
    return {"version": version, "image-tag": ref_name}


def platforms_of(ref, manifest):
    found = {
        entry["platform"]["architecture"]: entry["digest"]
        for entry in manifest.get("manifests", [])
        if entry.get("platform", {}).get("os") == "linux"
    }
    if not found:
        raise ReleaseError(f"{ref} is no list of images for platforms")
    return found


class Buildx:
    def manifest(self, ref):
        result = subprocess.run(
            ["docker", "buildx", "imagetools", "inspect", "--format", "{{json .Manifest}}", ref],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            raise ReleaseError(f"cannot read {ref}: {result.stderr.strip()}")
        return json.loads(result.stdout)

    def digest(self, ref):
        return self.manifest(ref)["digest"]

    def platforms(self, ref):
        return platforms_of(ref, self.manifest(ref))


class Attestations:
    PROVENANCE = "https://slsa.dev/provenance/v1"
    WORKFLOW = ".github/workflows/release.yml"

    def __init__(self, source, version, commit):
        self.source = source
        self.branch = f"release/{version}"
        self.commit = commit

    def verify(self, repository, digest, predicate=PROVENANCE):
        result = subprocess.run(
            [
                "gh", "attestation", "verify", f"oci://{repository}@{digest}",
                "--repo", self.source,
                "--signer-workflow", f"{self.source}/{self.WORKFLOW}",
                "--source-ref", f"refs/heads/{self.branch}",
                "--source-digest", self.commit,
                "--predicate-type", predicate,
            ],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            raise ReleaseError(
                f"{repository}@{digest} has no {predicate} from {self.WORKFLOW} of {self.source} "
                f"at {self.commit} of {self.branch}: {result.stderr.strip()}"
            )


def digests(registry, tag, names, images):
    return {name: images.digest(f"{registry}/jaypay-rs-{name}:{tag}") for name in names}


def subjects(registry, tag, names, images):
    return [
        {
            "image": name, "name": f"{registry}/jaypay-rs-{name}", "digest": digest,
            "platforms": images.platforms(f"{registry}/jaypay-rs-{name}@{digest}"),
        }
        for name, digest in digests(registry, tag, names, images).items()
    ]


def main(argv):
    try:
        if argv[:1] == ["resolve"] and len(argv) == 3:
            for key, value in resolve(argv[1], argv[2]).items():
                print(f"{key}={value}")
        elif argv[:1] == ["subjects"] and len(argv) >= 4:
            print(f"subjects={json.dumps(subjects(argv[1], argv[2], argv[3:], Buildx()))}")
        else:
            print(
                "usage: release_candidate.py resolve <ref type> <ref name>\n"
                "       release_candidate.py subjects <registry> <tag> <image>...",
                file=sys.stderr,
            )
            return 2
    except ReleaseError as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
