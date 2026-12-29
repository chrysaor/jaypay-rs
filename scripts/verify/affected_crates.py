import json
import os
import re
import subprocess
import sys


QUIET_FOLDERS = {".github", "agent", "deploy", "docs", "frontend", "infra", "scripts"}
QUIET_FILES = {".gitignore", ".trivyignore.yaml", "LICENSE", "image-exceptions.json", "zap-baseline.json"}
TEST_RULES = {
    ".github/workflows/ci.yml",
    "scripts/verify/affected_crates.py",
    "scripts/verify/backend-timings.json",
    "scripts/verify/backend_scope.py",
    "scripts/verify/backend_shares.py",
    "scripts/verify/deadline.py",
    "scripts/verify/remove-left-test-containers.sh",
    "scripts/verify/verify.sh",
}


def quiet(path):
    if path in TEST_RULES:
        return False
    folder, _, rest = path.partition("/")
    return folder in QUIET_FOLDERS if rest else path in QUIET_FILES or path.endswith(".md")


def crate_folders(metadata):
    members = set(metadata["workspace_members"])
    return {
        package["name"]: os.path.dirname(package["manifest_path"])
        for package in metadata["packages"]
        if package["id"] in members
    }


def dependents(metadata, folders):
    by_folder = {folder: name for name, folder in folders.items()}
    found = {name: set() for name in folders}
    for package in metadata["packages"]:
        if package["name"] not in folders:
            continue
        for dependency in package["dependencies"]:
            used = by_folder.get(dependency.get("path", ""))
            if used:
                found[used].add(package["name"])
    return found


def paths_read(source, top_folders):
    found = set()
    for literal in re.findall(r'"([^"\s]+)"', source):
        path = re.sub(r"^(?:\.\./)+", "", literal).rstrip("/")
        if "/" in path and path.split("/", 1)[0] in top_folders:
            found.add(path)
    return found


def relative_reads(source, file_folder, crate_folder, root):
    found = set()
    for literal in re.findall(r'"(\.\./[^"\s]*)"', source):
        if re.fullmatch(r"(?:\.\./?)+", literal):
            continue
        for base in (file_folder, crate_folder):
            target = os.path.normpath(os.path.join(base, literal))
            if target.startswith(root + os.sep) and os.path.exists(target):
                found.add(os.path.relpath(target, root))
    return found


def reads_of_crates(root, folders):
    top_folders = {
        name for name in os.listdir(root) if name != "backend" and not name.startswith(".") and os.path.isdir(os.path.join(root, name))
    }
    reads = {}
    for name, folder in folders.items():
        found = set()
        for walked, _, files in os.walk(folder):
            if os.sep + "target" in walked[len(folder) :]:
                continue
            for file in files:
                if file.endswith(".rs"):
                    with open(os.path.join(walked, file), encoding="utf-8") as source:
                        text = source.read()
                    found |= paths_read(text, top_folders) | relative_reads(text, walked, folder, root)
        reads[name] = found
    return reads


def read_by(reads, path):
    return {name for name, paths in reads.items() if any(path == read or path.startswith(read + "/") for read in paths)}


def affected(metadata, root, changed, reads):
    folders = crate_folders(metadata)
    backend = os.path.join(root, "backend")
    hit, readers = set(), set()
    for path in changed:
        full = os.path.join(root, path)
        readers |= read_by(reads, path)
        if not full.startswith(backend + os.sep):
            if not quiet(path):
                return None
            continue
        owner = next((name for name, folder in folders.items() if full.startswith(folder + os.sep)), None)
        if owner is None:
            return None
        hit.add(owner)
    used_by = dependents(metadata, folders)
    pending = list(hit)
    while pending:
        for user in used_by[pending.pop()]:
            if user not in hit:
                hit.add(user)
                pending.append(user)
    return sorted(hit | readers)


def changed_files(root, base):
    def paths(*command):
        listed = subprocess.run(command, cwd=root, check=True, capture_output=True, text=True).stdout
        return {path for path in listed.split("\0") if path}

    return sorted(
        paths("git", "diff", "--name-only", "--no-renames", "-z", f"{base}...HEAD")
        | paths("git", "diff", "--name-only", "--no-renames", "-z", "HEAD")
        | paths("git", "ls-files", "--others", "--exclude-standard", "-z")
    )


def main():
    root = os.path.abspath(sys.argv[1])
    base = sys.argv[2]
    if not base:
        print("all")
        return
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            cwd=os.path.join(root, "backend"),
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    found = affected(metadata, root, changed_files(root, base), reads_of_crates(root, crate_folders(metadata)))
    print("all" if found is None else " ".join(found) or "none")


if __name__ == "__main__":
    main()
