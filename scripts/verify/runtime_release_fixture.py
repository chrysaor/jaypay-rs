from hashlib import sha256
from http.client import IncompleteRead
import json

from runtime_intake import revision
from runtime_release import PREFIX, SOURCE, ReleaseError, SBOMS, proof, release_candidate, release_manifest


def approved_proof(target, evidence, fault=None):
    repo, _, suffix = target.partition("@")
    child, _, platform = suffix.partition("/")
    version = "0.23.0"
    commit = revision("candidate")[:40]
    children = {arch: child if platform == "linux/" + arch else "sha256:" + revision(arch)
                for arch in ("amd64", "arm64")}
    descriptors = [dict(platform=dict(os="linux", architecture=arch), digest=digest)
                   for arch, digest in children.items()]
    if fault == "duplicate":
        descriptors.append(descriptors[0])
    if fault == "platform":
        descriptors.reverse()
        descriptors[0]["digest"] = descriptors[1]["digest"]
    body = json.dumps(dict(manifests=descriptors)).encode()
    index = "sha256:" + sha256(body).hexdigest()
    name = "other" if fault == "repository" else repo.removeprefix(PREFIX)
    image = dict(name=name, digest=index, platforms=children)
    chart = dict(name="chart", digest="sha256:" + revision("chart"))
    content = release_manifest.text(dict(version=version, commit=commit, images=[image], charts=[chart])).encode()
    releases = [("v" + version, commit, content)]
    if fault == "ambiguous":
        releases.append(("v0.24.0", commit, content.replace(b"0.23.0", b"0.24.0")))

    def api(path):
        if path == f"repos/{SOURCE}/git/ref/tags/v{version}":
            return dict(object=dict(type="commit" if fault == "legacy" else "tag", sha=revision("tag")[:40]))
        approved = sha256(content + (b" " if fault == "bytes" else b"")).hexdigest()
        return dict(object=dict(type="commit", sha="" if fault == "commit" else commit),
                    message="release-manifest sha256:" + approved)

    def manifest(repository, digest):
        if fault == "truncated":
            raise IncompleteRead(body[:-1], 1)
        return digest, body + (b" " if fault == "index" else b"")

    class Verified:
        def __init__(self, source, release, candidate):
            if fault == "source" or (source, release, candidate) != (SOURCE, version, commit):
                raise ReleaseError

        def verify(self, repository, digest, predicate):
            provenance = release_candidate.Attestations.PROVENANCE
            missing = {"provenance": provenance, "missing": SBOMS[0], "spdx": SBOMS[1]}
            expected = index if predicate == provenance else child
            if (repository, digest) != (repo, expected) or predicate == missing.get(fault):
                raise ReleaseError

    return proof(target, evidence, releases, api, manifest, Verified)
