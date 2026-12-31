import re
from uuid import UUID

from image_scan import canonical_image, findings
from runtime_coverage import verify_instances
from runtime_intake import metadata, revision, target_key
from runtime_inventory import DIGEST, INVALID, REPOSITORY, require
from runtime_plan import fixture, validate_result
from runtime_reports import scan_failure
from runtime_shared import PLATFORM, SCANNER, options


def target(repo, child, config, platform, variant):
    require(REPOSITORY.fullmatch(repo) and canonical_image(repo + "@" + child) == repo + "@" + child)
    require(DIGEST.fullmatch(child) and DIGEST.fullmatch(config) and child != config)
    require(platform == PLATFORM and variant == "v8")
    return target_key((repo, child, platform))


def plan_target(plan):
    require(re.fullmatch(r"lab[0-9]*", plan["batch"]) and type(plan["epoch"]) is int and plan["epoch"] == 1)
    image = plan["repo"] + "@" + plan["child"]
    require(plan["scanner"] == SCANNER.split("@")[1])
    require(plan["profile"] == "sha256:" + revision(options("os")[:-1] + [image]))
    return target(plan["repo"], plan["child"], plan["config"], plan["platform"], plan["variant"])


def classify(scope, initial, reference, observed, ledger, marker, plans):
    try:
        verify_instances(scope, initial, reference, observed, ledger, marker)
        require(set(plans) == {"A", "B", "C"})
        catalog = {name: plan_target(plan) for name, plan in plans.items()}
        require(len(set(catalog.values())) == 3)
        configs = {}
        for plan in plans.values():
            require(plan["scope"] == revision(scope))
            require(all(plan[key] == plans["A"][key] for key in ("batch", "starts", "deadline", "database", "db")))
            require(configs.setdefault(plan["child"], plan["config"]) == plan["config"])
        running = set()
        for row in ledger:
            running.add(target(*row[5:]))
            require(configs.setdefault(row[6], row[7]) == row[7])
        require(configs.keys().isdisjoint(configs.values()))
        listed = set(catalog.values())
        require(running & listed == {catalog["A"], catalog["C"]})
        return sorted(running - listed)
    except INVALID:
        raise ValueError("invalid_reports") from None


def check_report(plan, source, report, receipt, now):
    reason = "invalid_reports"
    try:
        key = plan_target(plan)
        require(source in ("daily", "runtime") and receipt["source"] == source)
        require(UUID(receipt["attempt"]).hex == receipt["attempt"])
        require(receipt["inputs"] == revision(plan))
        record = dict(exit_code=receipt["exit_code"], report=report, db=plan["db"])
        if "failure" in receipt:
            record["failure"] = receipt["failure"]
        failure = scan_failure(record, now)
        if failure:
            reason = failure
            raise ValueError
        require(receipt["report"] == revision(report))
        if receipt["supported"] is False:
            reason = "unsupported"
            raise ValueError
        require(receipt["supported"] is True)
        validate_result(fixture(plan, source), report, now)
        os = report["Metadata"].get("OS", {})
        if os.get("EOSL", False) is not False or any(row["Class"] != "os-pkgs" for row in report["Results"]):
            reason = "unsupported"
            raise ValueError
        raw = findings(report)
        rows = sorted({(key, item["id"], item["package"]) for item in raw})
        return dict(raw=raw, findings=[list(row) for row in rows], metadata=metadata(report, plan["db"], "0.76.2"))
    except INVALID:
        raise ValueError(reason) from None
