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


def tested_commit(commit):
    parents = git("rev-list", "--parents", "--max-count=1", commit).split()[1:]
    if len(parents) > 2:
        raise ReleaseError(f"{commit} merges {len(parents)} parents, not a release branch into master")
    tested = parents[1] if len(parents) == 2 else commit
    if git("rev-parse", f"{tested}^{{tree}}") != git("rev-parse", f"{commit}^{{tree}}"):
        raise ReleaseError(
            f"{commit} differs from {tested}, the head of the release branch it merges, "
            f"so no release candidate was built from what it holds"
        )
    return tested


def resolve(ref_type, ref_name):
    head = git("rev-parse", "HEAD")
    if ref_type != "tag":
        version = version_of(ref_name, "release/")
        return {"version": version, "image-tag": candidate_tag(version, head)}
    version = version_of(ref_name, "v")
    if subprocess.run(["git", "merge-base", "--is-ancestor", head, "origin/master"]).returncode != 0:
        raise ReleaseError(f"{ref_name} must point at a commit on master")
    return {"version": version, "image-tag": ref_name, "candidate-tag": candidate_tag(version, tested_commit(head))}


class Buildx:
    def digest(self, ref):
        result = subprocess.run(
            ["docker", "buildx", "imagetools", "inspect", "--format", "{{json .Manifest}}", ref],
            capture_output=True, text=True,
        )
        if result.returncode != 0:
            raise ReleaseError(f"cannot read {ref}: {result.stderr.strip()}")
        return json.loads(result.stdout)["digest"]

    def tag(self, source, target):
        subprocess.run(["docker", "buildx", "imagetools", "create", "--tag", target, source], check=True)


def promote(registry, candidate, tag, names, images):
    digests = {f"{registry}/jaypay-rs-{name}": images.digest(f"{registry}/jaypay-rs-{name}:{candidate}") for name in names}
    for repository, digest in digests.items():
        images.tag(f"{repository}@{digest}", f"{repository}:{tag}")
        published = images.digest(f"{repository}:{tag}")
        if published != digest:
            raise ReleaseError(f"{repository}:{tag} is {published}, not {digest} of {candidate}")
        print(f"{repository}:{tag} is {digest} of {candidate}")


def main(argv):
    try:
        if argv[:1] == ["resolve"] and len(argv) == 3:
            for key, value in resolve(argv[1], argv[2]).items():
                print(f"{key}={value}")
        elif argv[:1] == ["promote"] and len(argv) >= 5:
            promote(argv[1], argv[2], argv[3], argv[4:], Buildx())
        else:
            print(
                "usage: release_candidate.py resolve <ref type> <ref name>\n"
                "       release_candidate.py promote <registry> <candidate tag> <tag> <image>...",
                file=sys.stderr,
            )
            return 2
    except ReleaseError as error:
        print(f"::error::{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
