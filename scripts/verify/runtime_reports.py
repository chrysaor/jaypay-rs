from dataclasses import dataclass
import datetime
import json
from pathlib import Path
import re
import sys

import image_scan
import runtime_identity
from runtime_inventory import INVALID, LIMIT, notice_evidence, observations, require, unique_fields


def timestamp(text):
    require(re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:\d{2})", text))
    return datetime.datetime.fromisoformat(text.replace("Z", "+00:00"))


def scan_failure(record, now):
    require(type(record["exit_code"]) is int)
    if record["exit_code"] != 0:
        if "failure" not in record:
            return "scanner_errors"
        require(record["failure"] == "database")
        return "db_errors"
    require("failure" not in record)
    created = timestamp(record["report"]["CreatedAt"])
    require(created <= now)
    try:
        db = record["db"]
        require(type(db["Version"]) is int and db["Version"] == 2)
        require(timestamp(db["UpdatedAt"]) <= created and now < timestamp(db["NextUpdate"]))
    except INVALID:
        return "db_errors"
    return None


def validate(report, image, platform, version):
    require(report["Trivy"] == {"Version": version})
    require(image_scan.valid_image_report(report) and image_scan.matches_request(report, image, platform))
    metadata = report["Metadata"]
    if "RepoDigests" in metadata:
        digests = metadata["RepoDigests"]
        require(isinstance(digests, list) and all(re.fullmatch(r"[^@\s]+@sha256:[a-f0-9]{64}", d) for d in digests))
        require(image_scan.canonical_image(image) in {image_scan.canonical_image(d) for d in digests})
    config = metadata["ImageConfig"]
    require((config["os"], config["architecture"]) == tuple(platform.split("/")))
    require(any(result.get("Class") in ("os-pkgs", "lang-pkgs") for result in report["Results"]))
    seen = {}
    for result in report["Results"]:
        for item in result.get("Vulnerabilities", []):
            key = tuple(item.get(field, "") for field in ("VulnerabilityID", "PkgName", "InstalledVersion", "FixedVersion"))
            require(all(value == value.strip() for value in key))
            evidence = item["Severity"], item.get("PublishedDate")
            require(seen.setdefault(key, evidence) == evidence)
    return report


def policy_name(repository, released):
    if released:
        alias = image_scan.exception_image(repository, "ghcr.io/chrysaor")
        if alias != repository:
            return alias
    return image_scan.canonical_image(repository)


def policy_entries(text, today):
    require(isinstance(json.loads(text, object_pairs_hook=unique_fields)["exceptions"], list))
    entries, problems = image_scan.read_exceptions(text, today)
    require(not problems)
    keys = set()
    for entry in entries:
        if not image_scan.OURS.fullmatch(entry["image"]):
            entry["image"] = image_scan.canonical_image(entry["image"])
        keys.add((entry["image"], entry["id"], entry["package"]))
    require(len(entries) == len(keys))
    return entries


@dataclass
class ReportSet:
    records: list
    gaps: dict
    unmatched: int
    unused: set
    unfixed: set
    scans: dict

    def uncovered(self):
        return set().union(*self.gaps.values())


def collect_reports(data, targets, versions, now, exceptions, version, expected=(), configs=None):
    scans = {}
    records, seen = [], {}
    gaps = dict(missing_reports=targets.copy(), db_errors=set(), scanner_errors=set(), invalid_reports=set())
    unmatched = 0
    unused, unfixed = set(), set()
    reports = data.get("reports")
    if not isinstance(reports, list):
        if not targets:
            unmatched += 1
        reports = []
    for record in reports:
        try:
            target = record["name"], record["digest"], record["platform"]
            require(target in targets)
        except INVALID:
            unmatched += 1
            continue
        gaps["missing_reports"].discard(target)
        name, digest, platform = target
        try:
            failure = scan_failure(record, now)
            if failure:
                gaps[failure].add(target)
                continue
            image = name + "@" + digest
            report = validate(record["report"], image, platform, version)
            if target in expected:
                metadata = report["Metadata"]
                require(metadata["ImageID"] == configs[digest])
                require(report["ArtifactName"] == image and image in metadata["RepoDigests"])
                for reference in metadata["RepoDigests"]:
                    child = reference.partition("@")[2]
                    require(child not in configs or configs[child] == metadata["ImageID"])
            serialized = json.dumps(record, sort_keys=True)
            if seen.setdefault(target, serialized) != serialized:
                gaps["invalid_reports"].add(target)
            policy = exceptions if target not in versions or set(versions[target]) == {data["approved"]} else []
            scan = image_scan.evaluate(image, report, policy, now.date(), policy_name(name, target in versions))
            scans[target] = report, record["db"], version
            for entries, keys in ((scan["unused"], unused), (scan["unfixed"], unfixed)):
                keys.update((target, item["id"], item["package"]) for item in entries)
            blocked = [dict(id=item["id"], package=item["package"]) for item in scan["blocked"]]
            records.append(dict(name=name, digest=digest, platform=platform, blocked=blocked, error=False))
        except INVALID:
            gaps["invalid_reports"].add(target)
    return ReportSet(records, gaps, unmatched, unused, unfixed, scans)


def report_evidence(data, now, exceptions, version):
    require("runtime" not in data and "attestations" not in data)
    data, expected, configs = runtime_identity.resolve(data)
    result, targets, versions, listed = observations(data)
    reports = collect_reports(data, targets, versions, now, exceptions, version, expected, configs)
    uncovered = reports.uncovered()
    notices, findings = notice_evidence(dict(runtime=reports.records, daily=data.get("daily")), targets, listed)
    notices["scan_errors"] += len(uncovered) + reports.unmatched
    notices["complete"] = (notices["complete"] and result["complete"] and not notices["scan_errors"]
                           and not any(result[k] for k in ("unlisted", "ambiguous", "unexpected")))
    summary = dict(result, **notices, unused=len(reports.unused), unfixed=len(reports.unfixed), covered_targets=len(targets - uncovered))
    summary.update({reason: len(items) for reason, items in reports.gaps.items()})
    evidence = frozenset(("release" if target in versions else "third-party", target, advisory, package,
                          data["environment"] if target in targets else None)
                         for target, advisory, package in findings)
    return summary, evidence


def compare(data, now, exceptions, version):
    return report_evidence(data, now, exceptions, version)[0]


def evaluate(data, now, policy_text, version):
    try:
        return compare(data, now, policy_entries(policy_text, now.date()), version)
    except INVALID:
        return dict(complete=False, scan_errors=1)


def main():
    try:
        raw = sys.stdin.buffer.read(LIMIT + 1)
        require(len(raw) <= LIMIT)
        data = json.loads(raw.decode(), object_pairs_hook=unique_fields)
        pin, = sys.argv[1:]
        version = re.fullmatch(r"aquasec/trivy:(\d+\.\d+\.\d+)@sha256:[0-9a-f]{64}", pin)[1]
        policy = Path("image-exceptions.json").read_text()
        result = evaluate(data, datetime.datetime.now(datetime.timezone.utc), policy, version)
    except INVALID + (OSError,):
        result = dict(complete=False, scan_errors=1)
    print(json.dumps(result, sort_keys=True))
    return 0 if result["complete"] and not result["blocked"] and not result["unused"] else 1


if __name__ == "__main__":
    sys.exit(main())
