#!/usr/bin/env python3
import argparse
import datetime
import glob
import json
import os
import re
import subprocess
import sys

BLOCKING = ("CRITICAL", "HIGH")
LONGEST_EXCEPTION = {"CRITICAL": 30, "HIGH": 90}
UNFIXED_FOR_AT_MOST = {"CRITICAL": 30, "HIGH": 90}
FIELDS = ("image", "severity", "reason", "issue", "expires", "findings")
ISSUE = re.compile(r"^https://github\.com/[\w.-]+/[\w.-]+/issues/\d+$")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
OURS = re.compile(r"^jaypay/([a-z0-9-]+)$")
FROM = re.compile(r"^FROM\s+(\S+)", re.MULTILINE)


def repository(reference):
    name = reference.split("@", 1)[0]
    head, _, last = name.rpartition("/")
    return f"{head}/{last.split(':', 1)[0]}" if head else last.split(":", 1)[0]


def exception_image(reference, registry):
    name = repository(reference)
    released = f"{registry}/jaypay-rs-"
    if registry and name.startswith(released):
        return "jaypay/" + name[len(released):]
    return name


def working_tree_image(service):
    match = OURS.match(service.get("image") or "")
    if match and service.get("build"):
        return f"localhost/jaypay-rs-{match.group(1)}:working-tree"
    return None


def image_values(value):
    if isinstance(value, dict):
        for key, item in value.items():
            if key == "image" and isinstance(item, str):
                yield item
            else:
                yield from image_values(item)
    elif isinstance(value, list):
        for item in value:
            yield from image_values(item)


def third_party(services, manifests, read_dockerfile, registry):
    images = set()
    for service in services.values():
        image = service.get("image") or ""
        if OURS.match(image):
            continue
        if service.get("build"):
            stages = FROM.findall(read_dockerfile(service["build"]))
            images.update(stages[-1:])
        elif image:
            images.add(image)
    published = (f"{registry}/jaypay-rs-", "localhost/jaypay-rs-")
    for manifest in manifests:
        images.update(image for image in image_values(manifest) if not image.startswith(published))
    return sorted(images)


def read_exceptions(text, today):
    problems = []
    exceptions = []
    seen = set()
    for index, entry in enumerate(json.loads(text).get("exceptions", [])):
        where = f"exception {index + 1}"
        missing = [field for field in FIELDS if not entry.get(field) or (isinstance(entry.get(field), str) and not entry[field].strip())]
        unknown = sorted(set(entry) - set(FIELDS))
        if missing or unknown:
            problems.append(f"{where}: needs {', '.join(FIELDS)} and nothing else, "
                            f"{'missing ' + ', '.join(missing) if missing else 'unknown ' + ', '.join(unknown)}")
            continue
        where = f"{where} ({entry['image']} {entry['severity']})"
        if repository(entry["image"]) != entry["image"]:
            problems.append(f"{where}: name the image as a repository, without its tag or digest")
            continue
        if entry["severity"] not in BLOCKING:
            problems.append(f"{where}: severity is {' or '.join(BLOCKING)}, the severities that block")
            continue
        if not ISSUE.match(entry["issue"]):
            problems.append(f"{where}: issue must link a GitHub issue, https://github.com/<owner>/<repository>/issues/<number>")
            continue
        try:
            expires = datetime.date.fromisoformat(entry["expires"]) if DATE.match(entry["expires"]) else None
        except ValueError:
            expires = None
        if expires is None:
            problems.append(f"{where}: expires must be a date YYYY-MM-DD")
            continue
        longest = LONGEST_EXCEPTION[entry["severity"]]
        if expires - today > datetime.timedelta(days=longest):
            problems.append(f"{where}: expires on {expires}, an exception for {entry['severity']} lasts at most {longest} days, "
                            f"until {today + datetime.timedelta(days=longest)}")
            continue
        listed = entry["findings"] if isinstance(entry["findings"], list) else []
        if not listed or any(not isinstance(f, dict) or set(f) != {"id", "package"} or not all(str(v).strip() for v in f.values()) for f in listed):
            problems.append(f"{where}: findings must list each finding as {{\"id\": ..., \"package\": ...}}")
            continue
        for item in listed:
            key = (entry["image"], item["id"], item["package"])
            if key in seen:
                problems.append(f"{where}: {item['id']} {item['package']} is listed twice")
                continue
            seen.add(key)
            exceptions.append({"image": entry["image"], "id": item["id"], "package": item["package"], "severity": entry["severity"],
                               "reason": entry["reason"], "issue": entry["issue"], "expires": entry["expires"], "expired": expires < today})
    return exceptions, problems


def findings(report):
    seen = {}
    for result in report.get("Results") or []:
        for vulnerability in result.get("Vulnerabilities") or []:
            item = {
                "id": vulnerability.get("VulnerabilityID", ""),
                "package": vulnerability.get("PkgName", ""),
                "installed": vulnerability.get("InstalledVersion", ""),
                "fixed": vulnerability.get("FixedVersion", ""),
                "severity": vulnerability.get("Severity", "UNKNOWN"),
                "published": (vulnerability.get("PublishedDate") or "")[:10],
            }
            seen.setdefault((item["id"], item["package"], item["installed"], item["fixed"]), item)
    return list(seen.values())


def overdue(item, today):
    if not DATE.match(item["published"]):
        return False
    waited = today - datetime.date.fromisoformat(item["published"])
    return waited > datetime.timedelta(days=UNFIXED_FOR_AT_MOST[item["severity"]])


def evaluate(image, report, exceptions, today, named=None):
    result = {"image": image, "error": report is None, "blocked": [], "accepted": [], "unfixed": [], "informed": {}, "unused": []}
    if report is None:
        return result
    own = {(e["id"], e["package"]): e for e in exceptions if e["image"] == (named or repository(image))}
    used = set()
    for item in findings(report):
        if item["severity"] not in BLOCKING:
            result["informed"][item["severity"]] = result["informed"].get(item["severity"], 0) + 1
            continue
        if not item["fixed"]:
            result["unfixed"].append({**item, "overdue": overdue(item, today)})
            continue
        entry = own.get((item["id"], item["package"]))
        if entry is not None:
            used.add((item["id"], item["package"]))
        if entry is None:
            result["blocked"].append({**item, "note": "fixed in " + item["fixed"]})
        elif entry["expired"]:
            result["blocked"].append({**item, "note": f"its exception expired on {entry['expires']}"})
        elif BLOCKING.index(item["severity"]) < BLOCKING.index(entry["severity"]):
            result["blocked"].append({**item, "note": f"its exception accepts {entry['severity']} only"})
        else:
            result["accepted"].append({**item, "note": f"accepted until {entry['expires']}: {entry['reason']} {entry['issue']}"})
    result["unused"] = [entry for key, entry in sorted(own.items()) if key not in used]
    return result


def fails(results):
    return any(r["error"] or r["blocked"] or r["unused"] for r in results)


def result_records(results):
    return [{"image": r["image"], "blocked": len(r["blocked"]), "unused": len(r["unused"]), "error": r["error"]} for r in results]


def unfixed_note(item):
    since = f"published {item['published']}" if item["published"] else "no publication date"
    if item["overdue"]:
        return f"{since}, past {UNFIXED_FOR_AT_MOST[item['severity']]} days without a fix"
    return since


def print_result(result):
    print(f"==> {result['image']}")
    if result["error"]:
        print("  the scan did not run")
    for kind in ("blocked", "accepted"):
        for item in sorted(result[kind], key=lambda f: (f["severity"], f["id"], f["package"])):
            print(f"  {kind.upper():8} {item['severity']:8} {item['id']} {item['package']} {item['installed']}, {item['note']}")
    for item in sorted(result["unfixed"], key=lambda f: (f["severity"], f["id"], f["package"])):
        print(f"  {'OVERDUE' if item['overdue'] else 'NO FIX':8} {item['severity']:8} {item['id']} {item['package']} {item['installed']}, {unfixed_note(item)}")
        if item["overdue"] and os.environ.get("GITHUB_ACTIONS"):
            print(f"::warning title=No fix for {item['id']}::{result['image']} {item['package']} {item['installed']}, {unfixed_note(item)}")
    for entry in result["unused"]:
        print(f"  UNUSED   the exception of {entry['id']} {entry['package']} matches no fixable finding, remove it")
    if result["informed"]:
        print("  not blocking: " + ", ".join(f"{count} {severity}" for severity, count in sorted(result["informed"].items())))


def summary_markdown(results):
    lines = ["| Image | Blocked | Accepted | Unused exceptions | No fix | Not blocking |", "| --- | --- | --- | --- | --- | --- |"]
    for r in results:
        blocked = "scan failed" if r["error"] else ", ".join(f"{f['id']} {f['package']}" for f in r["blocked"]) or "none"
        accepted = str(len(r["accepted"])) if r["accepted"] else "none"
        unused = ", ".join(f"{e['id']} {e['package']}" for e in r["unused"]) or "none"
        unfixed = str(len(r["unfixed"])) if r["unfixed"] else "none"
        informed = ", ".join(f"{count} {severity}" for severity, count in sorted(r["informed"].items())) or "none"
        lines.append(f"| `{r['image']}` | {blocked} | {accepted} | {unused} | {unfixed} | {informed} |")
    unfixed = [(r["image"], f) for r in results for f in r["unfixed"]]
    if unfixed:
        lines += ["", f"{len(unfixed)} HIGH or CRITICAL finding(s) without a fixed version, not blocking:", "",
                  "| Image | Severity | Finding | Package | Installed | Since |", "| --- | --- | --- | --- | --- | --- |"]
        for image, f in sorted(unfixed, key=lambda pair: (not pair[1]["overdue"], pair[0], pair[1]["id"])):
            lines.append(f"| `{image}` | {f['severity']} | {f['id']} | {f['package']} | {f['installed']} | {unfixed_note(f)} |")
    return "\n".join(lines) + "\n"


def trivy_command(args, image):
    command = ["docker", "run", "--rm", "-v", f"{args.cache}:/root/.cache/trivy"]
    if args.source == "docker":
        command += ["-v", "/var/run/docker.sock:/var/run/docker.sock"]
    command += [args.trivy, "image", "--format", "json", "--quiet", "--scanners", "vuln", "--image-src", args.source]
    if args.source == "remote" and args.platform:
        command += ["--platform", args.platform]
    return command + [image]


def distinct_keys(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError
    return fields


def canonical_image(reference):
    name, _, digest = reference.partition("@")
    first, slash, rest = name.partition("/")
    if not slash:
        name = "docker.io/library/" + name
    elif first in ("docker.io", "index.docker.io"):
        name = "docker.io/" + (rest if "/" in rest else "library/" + rest)
    elif "." not in first and ":" not in first and first != "localhost":
        name = "docker.io/" + name
    if digest:
        return repository(name) + "@" + digest
    return name if ":" in name.rsplit("/", 1)[-1] else name + ":latest"


def matches_request(report, image, platform):
    if canonical_image(report["ArtifactName"]) != canonical_image(image):
        return False
    if not platform:
        return True
    metadata = report.get("Metadata", {})
    if not isinstance(metadata, dict):
        return False
    config = metadata.get("ImageConfig", {})
    if not isinstance(config, dict):
        return False
    return all(config.get(key, expected) == expected
               for key, expected in zip(("os", "architecture", "variant"), platform.split("/")))


def valid_image_report(report):
    if not isinstance(report, dict) or type(report.get("SchemaVersion")) is not int or report["SchemaVersion"] != 2:
        return False
    if report.get("ArtifactType") != "container_image" or not isinstance(report.get("ArtifactName"), str) or not report["ArtifactName"].strip():
        return False
    results = report.get("Results", [])
    if not isinstance(results, list):
        return False
    for result in results:
        if not isinstance(result, dict) or not isinstance(result.get("Target"), str) or not result["Target"].strip():
            return False
        vulnerabilities = result.get("Vulnerabilities", [])
        if not isinstance(vulnerabilities, list):
            return False
        for item in vulnerabilities:
            if not isinstance(item, dict):
                return False
            if any(not isinstance(item.get(key), str) or not item[key].strip() for key in ("VulnerabilityID", "PkgName", "Severity")):
                return False
            if item["Severity"] not in ("UNKNOWN", "LOW", "MEDIUM", "HIGH", "CRITICAL"):
                return False
            if any(not isinstance(item.get(key, ""), str) for key in ("InstalledVersion", "FixedVersion", "PublishedDate")):
                return False
            for key in ("VulnerabilityID", "PkgName", "InstalledVersion", "FixedVersion"):
                item.get(key, "").encode("utf-8")
            if item.get("PublishedDate"):
                datetime.date.fromisoformat(item["PublishedDate"][:10])
    return True


def trivy_report(args, image):
    try:
        result = subprocess.run(trivy_command(args, image), capture_output=True, text=True)
        if result.returncode != 0:
            return None
        report = json.loads(result.stdout, object_pairs_hook=distinct_keys)
        return report if valid_image_report(report) and matches_request(report, image, args.platform) else None
    except (OSError, ValueError, RecursionError):
        return None


def compose_services(docker_dir):
    result = subprocess.run(["docker", "compose", "config", "--no-interpolate", "--format", "json"],
                            cwd=docker_dir, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"docker compose config failed:\n{result.stderr}")
    return json.loads(result.stdout)["services"]


def rendered_manifests(rendered_dir):
    paths = sorted(glob.glob(os.path.join(rendered_dir, "*.json")) + glob.glob(os.path.join(rendered_dir, "config", "*.json")))
    if not paths:
        sys.exit(f"{rendered_dir} holds no rendered manifests, run scripts/verify/verify.sh render")
    for path in paths:
        if os.path.basename(path) == "ci.json":
            continue
        with open(path, encoding="utf-8") as handle:
            for line in handle:
                if line.strip():
                    yield json.loads(line)


def list_command(args):
    docker_dir = os.path.join(args.root, "infra", "docker")

    def read_dockerfile(build):
        with open(os.path.join(build["context"], build.get("dockerfile", "Dockerfile")), encoding="utf-8") as handle:
            return handle.read()

    for image in third_party(compose_services(docker_dir), rendered_manifests(args.rendered), read_dockerfile, args.registry):
        print(image)


def today():
    return datetime.datetime.now(datetime.timezone.utc).date()


def checked_exceptions(path):
    with open(path, encoding="utf-8") as handle:
        exceptions, problems = read_exceptions(handle.read(), today())
    for problem in problems:
        print(f"{path}: {problem}")
    if problems:
        sys.exit(1)
    return exceptions


def check_command(args):
    exceptions = checked_exceptions(args.exceptions)
    expired = [e for e in exceptions if e["expired"]]
    for entry in expired:
        print(f"{args.exceptions}: the exception of {entry['image']} {entry['id']} {entry['package']} expired on {entry['expires']}, its finding blocks again")
    print(f"image-scan: {len(exceptions)} exception(s), {len(expired)} expired")


def scan_command(args):
    exceptions = checked_exceptions(args.exceptions)
    if not args.images:
        sys.exit("image-scan: no image to scan")
    if args.released and not args.released_exceptions:
        sys.exit("image-scan: --released needs --released-exceptions")
    results = []
    for image in args.images:
        results.append(evaluate(image, trivy_report(args, image), exceptions, today(), exception_image(image, args.ours)))
        print_result(results[-1])
    if args.released:
        accepted = checked_exceptions(args.released_exceptions)
        for image in args.released:
            results.append({**evaluate(image, trivy_report(args, image), accepted, today()), "unused": []})
            print_result(results[-1])
    if args.result:
        with open(args.result, "w", encoding="utf-8") as handle:
            json.dump(result_records(results), handle)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(summary_markdown(results))
    blocked = sum(len(r["blocked"]) for r in results)
    unfixed = sum(len(r["unfixed"]) for r in results)
    late = sum(1 for r in results for f in r["unfixed"] if f["overdue"])
    unused = sum(len(r["unused"]) for r in results)
    errors = sum(1 for r in results if r["error"])
    print(f"image-scan: {len(results)} image(s), {blocked} blocking finding(s), "
          f"{sum(len(r['accepted']) for r in results)} accepted, {unused} unused exception(s), {errors} failed scan(s), "
          f"{unfixed} without a fix ({late} past their limit)")
    sys.exit(1 if fails(results) else 0)


def main(argv):
    parser = argparse.ArgumentParser(prog="image_scan.py")
    commands = parser.add_subparsers(dest="command", required=True)
    listing = commands.add_parser("list")
    listing.add_argument("root")
    listing.add_argument("rendered")
    listing.add_argument("registry")
    scan = commands.add_parser("scan")
    scan.add_argument("--trivy", required=True)
    scan.add_argument("--cache", required=True)
    scan.add_argument("--source", choices=("docker", "remote"), required=True)
    scan.add_argument("--exceptions", required=True)
    scan.add_argument("--platform")
    scan.add_argument("--ours")
    scan.add_argument("--result")
    scan.add_argument("--released", action="append", default=[])
    scan.add_argument("--released-exceptions")
    scan.add_argument("images", nargs="*")
    check = commands.add_parser("check")
    check.add_argument("exceptions")
    args = parser.parse_args(argv)
    {"list": list_command, "scan": scan_command, "check": check_command}[args.command](args)


if __name__ == "__main__":
    main(sys.argv[1:])
