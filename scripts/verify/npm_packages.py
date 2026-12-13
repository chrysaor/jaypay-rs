import json
import os
import sys


def name_of(path):
    return path.rsplit("node_modules/", 1)[-1]


def problems(lock, allowed):
    licences = set(allowed.get("licences", []))
    scripts = allowed.get("installScripts", {})
    found, seen = [], set()
    for path, package in sorted(lock.get("packages", {}).items()):
        if "node_modules/" not in path or package.get("link"):
            continue
        name = name_of(path)
        version = package.get("version", "?")
        if package.get("hasInstallScript"):
            seen.add(name)
            if not str(scripts.get(name, "")).strip():
                found.append(f"{name} {version} has an install script and is not listed with a reason")
        licence = package.get("license")
        if not isinstance(licence, str) or not licence:
            found.append(f"{name} {version} names no licence")
        elif licence not in licences:
            found.append(f"{name} {version} has the licence {licence}, which is not allowed")
        resolved = package.get("resolved", "")
        if resolved and not resolved.startswith("https://registry.npmjs.org/"):
            found.append(f"{name} {version} does not come from the npm registry")
    for name in sorted(set(scripts) - seen):
        found.append(f"{name} is listed with an install script and the lock file has no such package")
    return found


def npmrc_problems(text):
    settings = dict(line.split("=", 1) for line in text.splitlines() if "=" in line)
    found = []
    if settings.get("ignore-scripts") != "true":
        found.append(".npmrc does not turn install scripts off")
    if not settings.get("min-release-age", "").isdigit() or int(settings["min-release-age"]) < 1:
        found.append(".npmrc sets no wait for a new release")
    return found


def main():
    frontend = sys.argv[1] if len(sys.argv) > 1 else "frontend"
    with open(os.path.join(frontend, "package-lock.json"), encoding="utf-8") as file:
        lock = json.load(file)
    with open(os.path.join(frontend, "npm-packages.json"), encoding="utf-8") as file:
        allowed = json.load(file)
    npmrc = os.path.join(frontend, ".npmrc")
    text = open(npmrc, encoding="utf-8").read() if os.path.exists(npmrc) else ""
    found = npmrc_problems(text) + problems(lock, allowed)
    for problem in found:
        print(f"npm-packages: {problem}")
    if not found:
        print(f"npm-packages: {len(lock.get('packages', {}))} entries of the lock file checked")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
