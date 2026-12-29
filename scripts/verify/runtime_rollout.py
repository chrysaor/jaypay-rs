import json
from copy import deepcopy

from runtime_inventory import INVALID, observations, require
from test_runtime_inventory import OTHER, REPO, fixture, pod


def compare(first, second, *, between=None):
    result = dict(snapshots=0, observations=0, unlisted=0, unexpected=0, ambiguous=0,
                  unresolved=0, bytes=0, complete=True)
    versions = set()
    targets = set()
    for snapshot in (first, second):
        try:
            counts, listed, _, _ = observations(snapshot)
            page, = snapshot["pages"]
            version = page["metadata"]["resourceVersion"]
            require(version not in versions)
            size = len(json.dumps(page, separators=(",", ":")).encode())
        except INVALID:
            result["complete"] = False
            continue
        versions.add(version)
        targets.update(listed)
        result["snapshots"] += 1
        result["bytes"] += size
        result["complete"] &= counts["complete"]
        for field in ("observations", "unlisted", "unexpected", "ambiguous", "unresolved"):
            result[field] += counts[field]
    result["targets"] = len(targets)
    if between is not None:
        counts, transient, _, _ = observations(between)
        require(counts["complete"] and transient)
        result["missed_targets"] = len(transient - targets)
    return result


def pinned(uid, child):
    item = pod(uid, child)
    item["spec"]["containers"][0]["image"] = REPO + "@" + child
    return item


def measure():
    first = fixture()
    current = deepcopy(first)
    current["approved"] = "0.24.0"
    amd, arm = "sha256:" + "e" * 64, "sha256:" + "f" * 64
    image = dict(name=REPO, digest="sha256:" + "0" * 64, platforms=dict(amd64=amd, arm64=arm))
    current["releases"].append(dict(version=current["approved"], images=[image]))
    for child, platform in ((amd, "linux/amd64"), (arm, "linux/arm64"), (OTHER, "linux/arm64")):
        current["descriptors"].append(dict(name=REPO, digest=child, platform=platform))

    between = deepcopy(current)
    between["pages"][0].update(metadata=dict(resourceVersion="2"), items=[pinned("short-job", arm)])
    page = current["pages"][0]
    page["metadata"]["resourceVersion"] = "3"
    page["items"][0] = pinned("replacement", amd)
    restarted = page["items"][1]["status"]["containerStatuses"][0]
    restarted["restartCount"] = 1
    restarted["state"]["running"]["startedAt"] = "2026-12-26T00:01:00Z"
    page["items"][2] = pinned("unlisted", OTHER)
    return compare(first, current, between=between)


if __name__ == "__main__":
    print(json.dumps(measure(), sort_keys=True))
