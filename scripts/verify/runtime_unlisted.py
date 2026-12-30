"""Offline proof for unlisted running images, separate from the listed scan resolver."""

from collections import Counter, defaultdict
import re

from image_scan import canonical_image
from runtime_intake import revision
from runtime_inventory import DIGEST, INVALID, KINDS, PLATFORMS, REPOSITORY, require

INSTANCE = ("uid", "kind", "name", "containerID")
BINDING = ("repository", "cluster", "namespace", "environment", "scope", "batch", "release_revision", "dependency_revision")


def identity(row):
    key = tuple(row[k] for k in INSTANCE)
    require(all(isinstance(v, str) and v and v == v.strip() for v in key))
    require(key[1] in dict(KINDS) and re.fullmatch("containerd://[0-9a-f]{64}", key[3]))
    return key


def reference(repo, digest):
    require(REPOSITORY.fullmatch(repo) and DIGEST.fullmatch(digest))
    return canonical_image(repo + "@" + digest)


def catalog(slot):
    require(all(isinstance(slot[k], str) and slot[k].strip() for k in BINDING))
    require(slot["release_complete"] is True and slot["dependency_complete"] is True)
    require(slot["observations_complete"] is True)
    platforms, listed, indexes = {}, set(), {}
    for group in ("releases", "dependencies"):
        for repo, child, platform in slot[group]:
            require(platform in PLATFORMS and platforms.setdefault(child, platform) == platform)
            listed.add((reference(repo, child), platform))
    for (repo, index, platform), child in slot["indexes"].items():
        require(index not in platforms and platform in PLATFORMS and DIGEST.fullmatch(child))
        require((reference(repo, child), platform) in listed)
        require(indexes.setdefault((reference(repo, index), platform), child) == child)
    return listed, platforms, indexes, {index for _, index, _ in slot["indexes"]}


def classify(slot, observations, proofs):
    """Only independent fixture proofs can establish a child. Never dereference a supplied name."""
    try:
        listed, platforms, indexes, index_ids = catalog(slot)
        require(isinstance(observations, list) and isinstance(proofs, list))
    except INVALID:
        return [], ["incomplete"]
    groups = defaultdict(lambda: [[], []])
    gaps = set()
    for i, rows in enumerate((observations, proofs)):
        for row in rows:
            try:
                groups[identity(row)][i].append(row)
            except INVALID:
                gaps.add("unresolved")
    names = Counter(key[:3] for key in groups)
    containers = Counter(key[3] for key in groups)
    records, by_child = [], defaultdict(set)
    for key, (seen, evidence) in sorted(groups.items()):
        try:
            require(names[key[:3]] == containers[key[3]] == 1)
            require(seen and evidence and all(row.get("running") is True and row == seen[0] for row in seen))
            require(all(row == evidence[0] for row in evidence))
            obs, proof = seen[0], evidence[0]
            require(set(obs) == set(INSTANCE) | {"image", "imageID", "running"})
            require(all(proof[k] == slot[k] for k in BINDING))
            child, platform = proof["child"], proof["platform"]
            ref = reference(proof["repo"], child)
            repo = ref.split("@")[0]
            require(repo.split("/")[0] in slot["origins"])
            require(platform in PLATFORMS and platforms.get(child, platform) == platform)
            require(DIGEST.fullmatch(proof["config"]) and proof["config"] == proof["runtime_config"])
            require(child not in index_ids and proof["config"] not in index_ids)
            require(child != proof["config"] and proof["config"] not in platforms)
            for field in ("image", "imageID"):
                name, pin = obs[field].split("@")
                image = reference(name, pin)
                require(image.split("@")[0] == repo)
                require(image == ref or indexes.get((image, platform)) == child)
            by_child[child].add((platform, proof["config"]))
            if (ref, platform) not in listed:
                row = dict(zip(INSTANCE, key), target=ref + "/" + platform)
                row["proof"] = revision([row, proof["config"], [slot[k] for k in BINDING]])
                records.append((child, row))
        except INVALID:
            gaps.add("unresolved")
    disputed = {child for child, values in by_child.items() if len(values) != 1}
    for child, values in by_child.items():
        for _, config in values:
            if config in by_child:
                disputed.update((child, config))
    if not groups or disputed:
        gaps.add("unresolved")
    return [row for child, row in records if child not in disputed], sorted(gaps)
