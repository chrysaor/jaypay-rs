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
LONGEST_EXCEPTION = datetime.timedelta(days=90)
FIELDS = ("image", "id", "package", "reason", "issue", "expires")
ISSUE = re.compile(r"^https://github\.com/[\w.-]+/[\w.-]+/issues/\d+$")
DATE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
OURS = re.compile(r"^jaypay/([a-z0-9-]+)$")
FROM = re.compile(r"^FROM\s+(\S+)", re.MULTILINE)


def repository(reference):
    name = reference.split("@", 1)[0]
    head, _, last = name.rpartition("/")
    return f"{head}/{last.split(':', 1)[0]}" if head else last.split(":", 1)[0]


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
        missing = [field for field in FIELDS if not str(entry.get(field) or "").strip()]
        unknown = sorted(set(entry) - set(FIELDS))
        if missing or unknown:
            problems.append(f"{where}: needs {', '.join(FIELDS)} and nothing else, "
                            f"{'missing ' + ', '.join(missing) if missing else 'unknown ' + ', '.join(unknown)}")
            continue
        where = f"{where} ({entry['image']} {entry['id']} {entry['package']})"
        if repository(entry["image"]) != entry["image"]:
            problems.append(f"{where}: name the image as a repository, without its tag or digest")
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
        if expires - today > LONGEST_EXCEPTION:
            problems.append(f"{where}: expires on {expires}, an exception lasts at most 90 days, until {today + LONGEST_EXCEPTION}")
            continue
        key = (entry["image"], entry["id"], entry["package"])
        if key in seen:
            problems.append(f"{where}: is listed twice")
            continue
        seen.add(key)
        exceptions.append({**entry, "expired": expires < today})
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
            }
            seen.setdefault((item["id"], item["package"], item["installed"], item["fixed"]), item)
    return list(seen.values())


def evaluate(image, report, exceptions):
    result = {"image": image, "error": report is None, "blocked": [], "accepted": [], "informed": {}, "unused": []}
    if report is None:
        return result
    own = {(e["id"], e["package"]): e for e in exceptions if e["image"] == repository(image)}
    used = set()
    for item in findings(report):
        if item["severity"] not in BLOCKING:
            result["informed"][item["severity"]] = result["informed"].get(item["severity"], 0) + 1
            continue
        entry = own.get((item["id"], item["package"]))
        if entry is not None:
            used.add((item["id"], item["package"]))
        if entry is not None and not entry["expired"]:
            result["accepted"].append({**item, "note": f"accepted until {entry['expires']}: {entry['reason']} {entry['issue']}"})
        else:
            note = f"its exception expired on {entry['expires']}" if entry is not None else ("fixed in " + item["fixed"] if item["fixed"] else "no fixed version")
            result["blocked"].append({**item, "note": note})
    result["unused"] = [entry for key, entry in sorted(own.items()) if key not in used]
    return result


def fails(results):
    return any(r["error"] or r["blocked"] or r["unused"] for r in results)


def print_result(result):
    print(f"==> {result['image']}")
    if result["error"]:
        print("  the scan did not run")
    for kind in ("blocked", "accepted"):
        for item in sorted(result[kind], key=lambda f: (f["severity"], f["id"], f["package"])):
            print(f"  {kind.upper():8} {item['severity']:8} {item['id']} {item['package']} {item['installed']}, {item['note']}")
    for entry in result["unused"]:
        print(f"  UNUSED   the exception of {entry['id']} {entry['package']} matches no finding, remove it")
    if result["informed"]:
        print("  not blocking: " + ", ".join(f"{count} {severity}" for severity, count in sorted(result["informed"].items())))


def summary_markdown(results):
    lines = ["| Image | Blocked | Accepted | Unused exceptions | Not blocking |", "| --- | --- | --- | --- | --- |"]
    for r in results:
        blocked = "scan failed" if r["error"] else ", ".join(f"{f['id']} {f['package']}" for f in r["blocked"]) or "none"
        accepted = ", ".join(f"{f['id']} {f['package']}" for f in r["accepted"]) or "none"
        unused = ", ".join(f"{e['id']} {e['package']}" for e in r["unused"]) or "none"
        informed = ", ".join(f"{count} {severity}" for severity, count in sorted(r["informed"].items())) or "none"
        lines.append(f"| `{r['image']}` | {blocked} | {accepted} | {unused} | {informed} |")
    return "\n".join(lines) + "\n"


def trivy_command(args, image):
    command = ["docker", "run", "--rm", "-v", f"{args.cache}:/root/.cache/trivy"]
    if args.source == "docker":
        command += ["-v", "/var/run/docker.sock:/var/run/docker.sock"]
    command += [args.trivy, "image", "--format", "json", "--quiet", "--scanners", "vuln", "--image-src", args.source]
    if args.source == "remote" and args.platform:
        command += ["--platform", args.platform]
    return command + [image]


def trivy_report(args, image):
    result = subprocess.run(trivy_command(args, image), capture_output=True, text=True)
    if result.returncode != 0:
        sys.stderr.write(result.stderr)
        return None
    return json.loads(result.stdout)


def compose_services(docker_dir):
    result = subprocess.run(["docker", "compose", "config", "--no-interpolate", "--format", "json"],
                            cwd=docker_dir, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"docker compose config failed:\n{result.stderr}")
    return json.loads(result.stdout)["services"]


def rendered_manifests(rendered_dir):
    paths = sorted(glob.glob(os.path.join(rendered_dir, "*.json")) + glob.glob(os.path.join(rendered_dir, "config", "*.json")))
    if not paths:
        sys.exit(f"{rendered_dir} holds no rendered manifests, run scripts/verify.sh render")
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


def checked_exceptions(path):
    today = datetime.datetime.now(datetime.timezone.utc).date()
    with open(path, encoding="utf-8") as handle:
        exceptions, problems = read_exceptions(handle.read(), today)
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
    results = []
    for image in args.images:
        results.append(evaluate(image, trivy_report(args, image), exceptions))
        print_result(results[-1])
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(summary_markdown(results))
    blocked = sum(len(r["blocked"]) for r in results)
    unused = sum(len(r["unused"]) for r in results)
    errors = sum(1 for r in results if r["error"])
    print(f"image-scan: {len(results)} image(s), {blocked} blocking finding(s), "
          f"{sum(len(r['accepted']) for r in results)} accepted, {unused} unused exception(s), {errors} failed scan(s)")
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
    scan.add_argument("images", nargs="*")
    check = commands.add_parser("check")
    check.add_argument("exceptions")
    args = parser.parse_args(argv)
    {"list": list_command, "scan": scan_command, "check": check_command}[args.command](args)


if __name__ == "__main__":
    main(sys.argv[1:])
