from datetime import date

import image_scan
from runtime_intake import revision, target_key
from runtime_inventory import DIGEST, INVALID, PLATFORMS, REPOSITORY, require
from runtime_release import bound
from runtime_reports import policy_entries, policy_name


def report_for(target, evidence):
    repo, _, suffix = target.partition("@")
    child, _, platform = suffix.partition("/")
    require(REPOSITORY.fullmatch(repo) and DIGEST.fullmatch(child) and platform in PLATFORMS)
    require(target == target_key((repo, child, platform)))
    raw = evidence["raw"]
    require(isinstance(raw, list) and revision(sorted(raw, key=revision)) == evidence["metadata"]["evidence"])
    rows = [dict(VulnerabilityID=item["id"], PkgName=item["package"], InstalledVersion=item["installed"],
                 FixedVersion=item["fixed"], Severity=item["severity"], PublishedDate=item["published"])
            for item in raw]
    report = dict(SchemaVersion=2, ArtifactType="container_image", ArtifactName=repo + "@" + child,
                  Results=[dict(Target=target, Vulnerabilities=rows)])
    require(image_scan.valid_image_report(report) and image_scan.findings(report) == raw)
    keys = sorted({(target, item["id"], item["package"]) for item in raw})
    require(evidence["findings"] == [list(key) for key in keys])
    return report


def evaluate(parts, text, day, context=None):
    try:
        require(isinstance(parts, list) and parts and type(day) is date)
        entries = policy_entries(text, day)
        reports, seen = {}, set()
        for part in parts:
            source, target, evidence = part["source"], part["target"], part["evidence"]
            require(source in ("daily", "runtime") and source == evidence["receipt"]["source"])
            require((source, target) not in seen)
            seen.add((source, target))
            report = report_for(target, evidence)
            digest = evidence["metadata"]["evidence"]
            require(reports.setdefault(target, (digest, report))[0] == digest)

        groups = {name: set() for name in ("accepted", "blocked", "unfixed", "unused", "informed")}
        release, held, zero = set(), [], []
        if context is not None:
            release = set(context["release"])
            dependencies = set(context["dependencies"])
            require(not release & dependencies and release | dependencies == reports.keys())
        for target, (digest, report) in reports.items():
            if target in release:
                proof = context["references"].get(target)
                if not bound(proof, target, digest):
                    held.append(target)
                    continue
            image = report["ArtifactName"]
            named = policy_name(image_scan.repository(image), target in release)
            result = image_scan.evaluate(image, report, entries, day, named)
            raw = image_scan.findings(report)
            if not raw:
                zero.append(target)
            for name, group in groups.items():
                items = result[name] if name != "informed" else [
                    item for item in raw if item["severity"] not in image_scan.BLOCKING]
                group.update((target, item["id"], item["package"]) for item in items)
        return dict({name: [list(key) for key in sorted(group)] for name, group in groups.items()},
                    zero=sorted(zero), held=sorted(held))
    except INVALID:
        raise ValueError from None
