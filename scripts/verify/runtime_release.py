from hashlib import sha256
from http.client import HTTPException
import json
import re

from runtime_inventory import INVALID, PLATFORMS, release_candidate, release_publication, require, unique_fields
from release_publication import PromotionError, ReleaseError, SBOMS, release_manifest


SOURCE = "chrysaor/jaypay-rs"
PREFIX = "ghcr.io/chrysaor/jaypay-rs-"


def approved_image(releases, api, repo, child, architecture):
    matches = []
    for tag, commit, content in releases:
        version = release_candidate.version_of(tag, "v")
        require(re.fullmatch("[0-9a-f]{40}", commit))
        document = release_manifest.parse(content.decode("utf-8"), version, commit)
        require(release_manifest.text(document).encode() == content)
        for image in document["images"]:
            if PREFIX + image["name"] == repo and image["platforms"][architecture] == child:
                matches.append((tag, commit, content, version, image))
    (tag, commit, content, version, image), = matches
    approved = release_publication.approved_hash(api, SOURCE, tag, commit)
    require(sha256(content).hexdigest() == approved)
    return version, commit, approved, image


def proof(target, evidence, releases, api, manifest, verifier=release_candidate.Attestations):
    try:
        repo, _, suffix = target.partition("@")
        child, _, platform = suffix.partition("/")
        require(re.fullmatch("[0-9a-f]{64}", evidence) and platform in PLATFORMS)
        require(repo.startswith(PREFIX) and re.fullmatch("[a-z0-9][a-z0-9._-]*", repo[len(PREFIX):]))
        version, commit, approved, image = approved_image(releases, api, repo, child, platform.split("/")[1])
        index = image["digest"]
        require(len({index, *image["platforms"].values()}) == 3)
        digest, body = manifest(repo, index)
        require(index == digest == "sha256:" + sha256(body).hexdigest())
        descriptors = json.loads(body, object_pairs_hook=unique_fields)["manifests"]
        linux = [(row["platform"]["architecture"], row["digest"]) for row in descriptors
                 if row["platform"]["os"] == "linux"]
        require(sorted(linux) == sorted(image["platforms"].items()))
        signatures = verifier(SOURCE, version, commit)
        provenance = release_candidate.Attestations.PROVENANCE
        signatures.verify(repo, index, provenance)
        for predicate in SBOMS:
            signatures.verify(repo, child, predicate)
        return dict(target=target, evidence=evidence, version=version, commit=commit, approved=approved,
                    index=index, source=SOURCE, predicates=[provenance, *SBOMS])
    except INVALID + (ReleaseError, PromotionError, OSError, HTTPException):
        return None


def bound(record, target, evidence):
    try:
        require(record["source"] == SOURCE and target.startswith(PREFIX))
        require(record["target"] == target and record["evidence"] == evidence)
        require(release_candidate.VERSION.fullmatch(record["version"]))
        require(re.fullmatch("[0-9a-f]{40}", record["commit"]))
        require(re.fullmatch("[0-9a-f]{64}", record["approved"]))
        require(re.fullmatch("sha256:[0-9a-f]{64}", record["index"]))
        require(record["predicates"] == [release_candidate.Attestations.PROVENANCE, *SBOMS])
        return True
    except INVALID:
        return False
