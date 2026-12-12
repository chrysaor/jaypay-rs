#!/usr/bin/env python3
import argparse
import json
import os
import re
import subprocess
import sys

RISKS = ("Informational", "Low", "Medium", "High")
FIELDS = ("rule", "name", "risk", "sites", "reason")
RULE = re.compile(r"^\d+$")
SITE = re.compile(r"^[a-z][a-z0-9-]*$")
URL = re.compile(r"^http://localhost:\d+/?$")


def read_baseline(text):
    problems = []
    document = json.loads(text)
    sites = document.get("sites")
    if not isinstance(sites, dict) or not sites:
        return {}, [], ["sites: needs an object of a name and a URL per site"]
    for name, url in sites.items():
        if not SITE.match(name):
            problems.append(f"site {name}: a name is lower case letters, digits and dashes")
        if not isinstance(url, str) or not URL.match(url):
            problems.append(f"site {name}: {url} is not a URL of the local stack, http://localhost:<port>")
    accepted = []
    seen = set()
    for index, entry in enumerate(document.get("accepted", [])):
        where = f"accepted rule {index + 1}"
        missing = [field for field in FIELDS if not entry.get(field)]
        unknown = sorted(set(entry) - set(FIELDS))
        if missing or unknown:
            problems.append(f"{where}: needs {', '.join(FIELDS)} and nothing else, "
                            f"missing {missing or 'none'}, unknown {unknown or 'none'}")
            continue
        where = f"accepted rule {entry['rule']}"
        if not RULE.match(str(entry["rule"])):
            problems.append(f"{where}: a rule is the number ZAP gives it")
        if entry["risk"] not in RISKS:
            problems.append(f"{where}: risk {entry['risk']} is not one of {', '.join(RISKS)}")
        if not isinstance(entry["sites"], list):
            problems.append(f"{where}: sites is a list of site names")
            continue
        for site in entry["sites"]:
            if site not in sites:
                problems.append(f"{where}: {site} is not a site of the file")
        if len(entry["reason"].strip()) < 20:
            problems.append(f"{where}: the reason says why the finding stays")
        if entry["rule"] in seen:
            problems.append(f"{where}: is listed twice, list every site in one entry")
        seen.add(entry["rule"])
        accepted.append(entry)
    return sites, accepted, problems


def findings(report):
    found = {}
    for site in report.get("site", []):
        for alert in site.get("alerts", []):
            rule = str(alert.get("pluginid", ""))
            risk = RISKS[int(alert.get("riskcode", 0))]
            name = alert.get("name") or alert.get("alert", "")
            entry = found.setdefault(rule, {"rule": rule, "name": name, "risk": risk, "uris": set()})
            if RISKS.index(risk) > RISKS.index(entry["risk"]):
                entry.update(name=name, risk=risk)
            entry["uris"].update(instance.get("uri", "") for instance in alert.get("instances", []))
    return sorted(({**entry, "uris": sorted(entry["uris"])} for entry in found.values()),
                  key=lambda finding: (-RISKS.index(finding["risk"]), finding["rule"]))


def decide(site, found, accepted):
    allowed = {entry["rule"]: entry for entry in accepted if site in entry["sites"]}
    blocking, kept = [], []
    for finding in found:
        entry = allowed.get(finding["rule"])
        if entry and RISKS.index(finding["risk"]) <= RISKS.index(entry["risk"]):
            kept.append(finding)
        else:
            blocking.append(finding)
    reported = {finding["rule"] for finding in found}
    unused = sorted(rule for rule in allowed if rule not in reported)
    return blocking, kept, unused


def zap_command(image, url, out, name):
    return ["docker", "run", "--rm", "--network", "host", "-v", f"{out}:/zap/wrk:rw", image,
            "zap-baseline.py", "-t", url, "-I", "-s", "-m", "1",
            "-J", f"{name}.json", "-r", f"{name}.html", "-w", f"{name}.md"]


def scan_site(image, name, url, out, run):
    path = os.path.join(out, f"{name}.json")
    if os.path.exists(path):
        os.remove(path)
    completed = run(zap_command(image, url, out, name))
    if not os.path.exists(path):
        return None, f"ZAP wrote no report, exit {completed.returncode}"
    with open(path, encoding="utf-8") as handle:
        report = json.load(handle)
    if completed.returncode not in (0, 2):
        return findings(report), f"ZAP stopped with exit {completed.returncode}"
    return findings(report), None


def lines_of(site, url, found, error, accepted):
    lines = [f"## {site} {url}"]
    failed = False
    if error:
        lines.append(f"FAIL {error}")
        failed = True
    if found is None:
        return lines, failed
    blocking, kept, unused = decide(site, found, accepted)
    for finding in blocking:
        lines.append(f"FAIL {finding['rule']} {finding['risk']} {finding['name']}, not accepted for {site}")
        lines.extend(f"     {uri}" for uri in finding["uris"][:5])
        failed = True
    for finding in kept:
        lines.append(f"accepted {finding['rule']} {finding['risk']} {finding['name']}")
    for rule in unused:
        lines.append(f"warning: accepted rule {rule} was not found on {site}, remove {site} from it if it stays away")
    if not blocking and not error:
        lines.append(f"pass, {len(kept)} accepted findings")
    return lines, failed


def scan(args, run=None):
    run = run or (lambda command: subprocess.run(command, check=False))
    with open(args.baseline, encoding="utf-8") as handle:
        sites, accepted, problems = read_baseline(handle.read())
    if problems:
        print("\n".join(problems), file=sys.stderr)
        return 1
    out = os.path.abspath(args.out)
    os.makedirs(out, exist_ok=True)
    os.chmod(out, 0o777)
    chosen = args.sites or list(sites)
    report = []
    failed = []
    for site in chosen:
        if site not in sites:
            print(f"{site} is not a site of {args.baseline}", file=sys.stderr)
            return 2
        found, error = scan_site(args.zap, site, sites[site], out, run)
        lines, site_failed = lines_of(site, sites[site], found, error, accepted)
        report.extend(lines + [""])
        if site_failed:
            failed.append(site)
    text = "\n".join(report)
    print(text)
    with open(os.path.join(out, "summary.md"), "w", encoding="utf-8") as handle:
        handle.write(text)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write("# ZAP baseline scan\n\n```\n" + text + "\n```\n")
    if failed:
        print(f"ZAP baseline failed on {', '.join(failed)}. Fix the finding, or accept it in {args.baseline} with the reason.",
              file=sys.stderr)
        return 1
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description="OWASP ZAP baseline scan of the sites of the running stack")
    parser.add_argument("--zap", required=True)
    parser.add_argument("--baseline", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("sites", nargs="*")
    return scan(parser.parse_args(argv))


if __name__ == "__main__":
    sys.exit(main())
