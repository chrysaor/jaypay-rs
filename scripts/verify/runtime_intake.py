from copy import deepcopy
from datetime import timedelta
from hashlib import sha256
import json

from image_scan import canonical_image, findings
from runtime_identity import resolve
from runtime_inventory import catalog, observations, require
from runtime_reports import collect_reports, policy_entries


def target_key(target):
    repo, child, platform = target
    return canonical_image(repo + "@" + child) + "/" + platform


def revision(value):
    return sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def binding(data, now, policy):
    require(now.utcoffset() == timedelta(0))
    policy = policy_entries(policy, now.date())
    versions, _, dependencies, _, _ = catalog(data)
    return dict(repository="example/repo", environments=[data["environment"]], approved=data["approved"],
                release=sorted(map(target_key, versions)), dependencies=sorted(map(target_key, dependencies)),
                environment_links={data["environment"]: "private-fixture/inventory"},
                catalog=sorted((target_key(t), sorted(entries.items())) for t, entries in versions.items()),
                date=now.date().isoformat(), policy=revision(sorted(policy, key=revision)),
                references={target_key(t): dict(sbom="fixture-sbom", attestation="fixture-provenance")
                            for t in versions})


def metadata(report, db, version):
    details = {key: db[key] for key in ("Version", "UpdatedAt", "NextUpdate")}
    return dict(created=report["CreatedAt"], db=details, scanner=version,
                evidence=revision(sorted(findings(report), key=revision)))


def snapshot(reports, targets, gaps, inventory):
    findings = set()
    for record in reports.records:
        key = target_key((record["name"], record["digest"], record["platform"]))
        findings.update((key, item["id"], item["package"]) for item in record["blocked"])
    for reason, failed in reports.gaps.items():
        gaps.update(f"{reason}:{target_key(target)}" for target in failed)
    if reports.unmatched:
        gaps.add("unmatched")
    gaps.update(json.dumps(["unused", target_key(target), advisory, package])
                for target, advisory, package in reports.unused)
    return dict(covered=sorted(target_key(t) for t in targets - reports.uncovered()),
                findings=sorted(findings), gaps=sorted(gaps), inventory=sorted(map(target_key, inventory)),
                metadata={target_key(t): metadata(*details) for t, details in reports.scans.items()})


def ordered(records):
    if not isinstance(records, list):
        return records
    result = deepcopy(records)
    for record in result:
        if not isinstance(record, dict) or not isinstance(record.get("report"), dict):
            continue
        rows = record["report"].get("Results")
        if isinstance(rows, list):
            for row in rows:
                if isinstance(row, dict) and isinstance(row.get("Vulnerabilities"), list):
                    row["Vulnerabilities"].sort(key=revision)
            rows.sort(key=revision)
    return result


def daily_snapshot(batch, data, targets, records, now, policy):
    versions, _, third_party, _, _ = catalog(data)
    require(targets <= versions.keys() | third_party)
    reports = collect_reports(dict(approved=data["approved"], reports=ordered(records)), targets, versions,
                              now, policy_entries(policy, now.date()), "0.76.2")
    return dict(snapshot(reports, targets, set(), set()), source="daily",
                batch=batch, history_complete=data["history_complete"], binding=binding(data, now, policy))


def runtime_snapshot(batch, data, now, policy):
    require(not {"daily", "runtime", "attestations"}.intersection(data))
    resolved, expected, configs = resolve(data)
    unlisted = set()
    result, targets, versions, _ = observations(resolved, unlisted)
    reports = collect_reports(dict(resolved, reports=ordered(resolved.get("reports"))), targets, versions,
                              now, policy_entries(policy, now.date()), "0.76.2", expected, configs)
    gaps = {key for key in ("unresolved", "unexpected", "ambiguous") if result[key]}
    if not result["complete"]:
        gaps.add("incomplete")
    return dict(snapshot(reports, targets, gaps, unlisted), source="runtime",
                batch=batch, history_complete=data["history_complete"], binding=binding(data, now, policy))
