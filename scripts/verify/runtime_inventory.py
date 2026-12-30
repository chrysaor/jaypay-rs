import datetime
import json
import pathlib
import re
import sys

from image_scan import repository

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "release"))

import release_candidate
import release_publication


DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
REPOSITORY = re.compile(r"[a-z0-9][a-z0-9.-]*(?::[0-9]+)?(?:/[a-z0-9][a-z0-9._-]*)+")
PLATFORMS = {"linux/amd64", "linux/arm64"}
LIMIT = 4 * 1024 * 1024
KINDS = (("containers", "containerStatuses"), ("initContainers", "initContainerStatuses"),
         ("ephemeralContainers", "ephemeralContainerStatuses"))
INVALID = (ValueError, KeyError, TypeError, AttributeError, RecursionError)


def require(condition):
    if not condition:
        raise ValueError


def named(items, key="name"):
    require(isinstance(items, list))
    result = {}
    for item in items:
        name = item[key]
        require(isinstance(name, str) and name.strip() and name not in result)
        result[name] = item
    return result


def catalog(data):
    releases = named(data["releases"], "version")
    require(data["approved"] in releases)
    versions, indexes, third_party = {}, {}, set()
    for version, release in releases.items():
        images = named(release["images"])
        require(images and release_candidate.VERSION.fullmatch(version))
        for repo, image in images.items():
            index, children = image["digest"], image["platforms"]
            require(REPOSITORY.fullmatch(repo) and DIGEST.fullmatch(index))
            require(set(children) == {"amd64", "arm64"} and len({index, *children.values()}) == 3)
            require(indexes.setdefault((repo, index), children) == children)
            for arch, child in children.items():
                require(DIGEST.fullmatch(child))
                versions.setdefault((repo, child, "linux/" + arch), {})[version] = index
    release_repos = {repo for repo, _ in indexes}
    require(isinstance(data["third_party"], list))
    for item in data["third_party"]:
        repo, child, platform = item["name"], item["digest"], item["platform"]
        require(REPOSITORY.fullmatch(repo) and DIGEST.fullmatch(child) and platform in PLATFORMS)
        require(repo not in release_repos)
        third_party.add((repo, child, platform))
    descriptors = {}
    require(isinstance(data["descriptors"], list))
    for item in data["descriptors"]:
        key = item["name"], item["digest"]
        descriptors[key] = item["platform"] if key not in descriptors else None
    manifests = {}
    for (_, index), children in indexes.items():
        require(manifests.setdefault(index, children) == children)
    platforms = {}
    for repo, digest, platform in versions.keys() | third_party:
        require(digest not in manifests)
        require(platforms.setdefault(digest, platform) == platform)
    for key, platform in descriptors.items():
        digest = key[1]
        if digest in manifests or platforms.get(digest, platform) != platform:
            descriptors[key] = None
    approved = {image["name"]: image["digest"] for image in releases[data["approved"]]["images"]}
    return versions, indexes, third_party, descriptors, approved


def containers(data):
    require(data["environment"] == "dev" and data["namespaces"] == ["dev"])
    pages = named(data["pages"], "namespace")
    require(set(pages) == {"dev"})
    page = pages["dev"]
    metadata = page["metadata"]
    remaining = metadata.get("remainingItemCount", 0)
    require(page["kind"] == "PodList" and metadata.get("continue", "") == "")
    require(isinstance(metadata["resourceVersion"], str) and metadata["resourceVersion"].strip())
    require(type(remaining) is int and remaining == 0 and isinstance(page["items"], list))
    seen = set()
    for pod in page["items"]:
        uid = pod["metadata"]["uid"]
        require(pod["metadata"]["namespace"] == "dev" and isinstance(uid, str) and uid.strip() and uid not in seen)
        seen.add(uid)
        for specs, statuses in KINDS:
            declared = named(pod["spec"].get(specs, []))
            require(declared or specs != "containers")
            actual = named(pod.get("status", {}).get(statuses, []))
            for name in declared.keys() | actual.keys():
                status = actual.get(name, {})
                state = status.get("state", {})
                if name in declared and set(state) == {"terminated"} and type(state["terminated"].get("exitCode")) is int:
                    continue
                yield declared.get(name, {}), status


def scan_findings(record, target):
    require(set(record) == {"name", "digest", "platform", "blocked", "error"})
    require(type(record["error"]) is bool and isinstance(record["blocked"], list))
    findings = set()
    for item in record["blocked"]:
        require(set(item) == {"id", "package"})
        for value in item.values():
            require(isinstance(value, str) and value and value == value.strip())
        findings.add((target, item["id"], item["package"]))
    return findings


def scan_evidence(records, allowed):
    if not isinstance(records, list):
        return set(), set(), 1, False
    seen, failures, blocked = {}, set(), set()
    consistent = True
    for index, record in enumerate(records):
        try:
            target = record["name"], record["digest"], record["platform"]
            if target not in allowed:
                consistent = False
                continue
        except INVALID:
            failures.add(index)
            continue
        try:
            findings = scan_findings(record, target)
        except INVALID:
            failures.add(target)
            continue
        if record["error"]:
            failures.add(target)
        blocked.update(findings)
        evidence = record["error"], findings
        if seen.setdefault(target, evidence) != evidence:
            consistent = False
    return set(seen), blocked, len(failures), consistent


def notice_evidence(data, targets, listed):
    _, daily, daily_errors, daily_ok = scan_evidence(data.get("daily"), listed)
    covered, runtime, runtime_errors, runtime_ok = scan_evidence(data.get("runtime"), targets)
    errors = daily_errors + runtime_errors
    findings = daily | runtime
    summary = dict(blocked=len(findings), shared=len(daily & runtime), runtime_only=len(runtime - daily),
                   scan_errors=errors, complete=daily_ok and runtime_ok and covered == targets and not errors)
    return summary, findings


def compare_notices(data, targets, listed):
    return notice_evidence(data, targets, listed)[0]


def compare_attestations(records, targets, versions):
    require(isinstance(records, list))
    provenance = release_candidate.Attestations.PROVENANCE
    sboms = release_publication.SBOMS
    supplied = set()
    for record in records:
        require(isinstance(record, dict) and set(record) == {"version", "name", "digest", "predicate"})
        version, repo = record["version"], record["name"]
        digest, predicate = record["digest"], record["predicate"]
        require(release_candidate.VERSION.fullmatch(version) and REPOSITORY.fullmatch(repo))
        require(DIGEST.fullmatch(digest) and predicate in (provenance, *sboms))
        supplied.add((version, repo, digest, predicate))
    required = set()
    for target in targets:
        matches = versions.get(target, {})
        if len(matches) != 1:
            continue
        repo, child, _ = target
        (version, index), = matches.items()
        required.add((version, repo, index, provenance))
        required.update((version, repo, child, predicate) for predicate in sboms)
    missing = required - supplied
    return dict(missing_attestations=len(missing), complete=bool(required) and not missing)


def observations(data, unlisted=None):
    versions, indexes, third_party, descriptors, approved = catalog(data)
    listed = versions.keys() | third_party
    repositories = {repo for repo, _, _ in listed}
    children = {(repo, digest) for repo, digest, _ in listed}
    require(type(data["history_complete"]) is bool)
    result = dict(observations=0, scan_targets=0, unlisted=0, unresolved=0, ambiguous=0, unexpected=0,
                  complete=data["history_complete"])
    targets = set()
    for spec, status in containers(data):
        try:
            state = status["state"]
            require(set(state) == {"running"})
            started = state["running"]["startedAt"]
            require("T" in started and datetime.datetime.fromisoformat(started.replace("Z", "+00:00")).tzinfo)
            result["observations"] += 1
            repo, child = status["imageID"].split("@")
            require(repo in repositories and DIGEST.fullmatch(child) and (repo, child) not in indexes)
            platform = descriptors[repo, child]
            require(platform in PLATFORMS)
            target = repo, child, platform
            require(target in listed or (repo, child) not in children)
            image = spec["image"]
            require(repository(image) == repo)
            require(re.fullmatch(re.escape(repo) + r"(:[A-Za-z0-9_][A-Za-z0-9_.-]{0,127})?", image.partition("@")[0]))
            pin = image.partition("@")[2]
            if "@" in image and pin != child:
                require(indexes[repo, pin][platform.split("/")[1]] == child)
            if target not in listed:
                require(data["history_complete"])
                if unlisted is not None:
                    unlisted.add(target)
                result["unlisted"] += 1
                continue
            targets.add(target)
            matches = versions.get(target, {})
            result["ambiguous"] += int(len(matches) > 1)
            wrong_index = pin and pin != child and pin != approved.get(repo)
            if matches and (data["approved"] not in matches or wrong_index):
                result["unexpected"] += 1
        except INVALID:
            result["unresolved"] += 1
            result["complete"] = False
    if not result["observations"]:
        result["complete"] = False
    result["scan_targets"] = len(targets)
    return result, targets, versions, listed


def inventory(data, notices, evidence):
    require(not (notices and evidence))
    require(notices or ("daily" not in data and "runtime" not in data))
    require(evidence or "attestations" not in data)
    require("reports" not in data)
    result, targets, versions, listed = observations(data)
    if notices:
        comparison = compare_notices(data, targets, listed)
        comparison["complete"] = comparison["complete"] and result["complete"] and not result["unlisted"]
        result.update(comparison)
    if evidence:
        comparison = compare_attestations(data["attestations"], targets, versions)
        comparison["complete"] = (comparison["complete"] and result["complete"]
                                  and not result["unlisted"] and not result["ambiguous"])
        result.update(comparison)
    return result


def evaluate(data, notices=False, evidence=False):
    try:
        return inventory(data, notices, evidence)
    except INVALID:
        missing = dict(blocked=0, shared=0, runtime_only=0, scan_errors=0) if notices else {}
        if evidence:
            missing["missing_attestations"] = 0
        return dict(observations=0, scan_targets=0, unlisted=0, unresolved=1, ambiguous=0,
                    unexpected=0, complete=False, **missing)


def unique_fields(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs))
    return fields


def main(notices=False, evidence=False):
    try:
        raw = sys.stdin.buffer.read(LIMIT + 1)
        require(len(raw) <= LIMIT)
        data = json.loads(raw.decode(), object_pairs_hook=unique_fields)
    except INVALID:
        data = None
    result = evaluate(data, notices, evidence)
    print(json.dumps(result, sort_keys=True))
    problems = ("unlisted", "ambiguous", "unexpected", "blocked")
    return 0 if result["complete"] and not any(result.get(key) for key in problems) else 1


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--notices"], ["--evidence"]):
        sys.exit(2)
    sys.exit(main(notices=sys.argv[1:] == ["--notices"], evidence=sys.argv[1:] == ["--evidence"]))
