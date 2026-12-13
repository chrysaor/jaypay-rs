import json
import os
import subprocess
import sys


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


def affected(metadata, root, changed):
    folders = crate_folders(metadata)
    backend = os.path.join(root, "backend")
    hit = set()
    for path in changed:
        full = os.path.join(root, path)
        if not full.startswith(backend + os.sep):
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
    return sorted(hit)


def changed_files(root, base):
    def lines(*command):
        return subprocess.run(command, cwd=root, check=True, capture_output=True, text=True).stdout.split()

    return sorted(
        set(lines("git", "diff", "--name-only", f"{base}...HEAD"))
        | set(lines("git", "diff", "--name-only", "HEAD"))
        | set(lines("git", "ls-files", "--others", "--exclude-standard"))
    )


def main():
    root = os.path.abspath(sys.argv[1])
    base = sys.argv[2]
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            cwd=os.path.join(root, "backend"),
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    found = affected(metadata, root, changed_files(root, base))
    print("all" if found is None else " ".join(found))


if __name__ == "__main__":
    main()
