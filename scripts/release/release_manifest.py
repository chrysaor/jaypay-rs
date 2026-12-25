import json
import re

from release_candidate import ReleaseError

NAME = "release-manifest.json"
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")
PLATFORMS = {"amd64", "arm64"}


def text(manifest):
    return json.dumps(manifest, indent=2, sort_keys=True) + "\n"


def shape_problem(manifest):
    for kind in ("images", "charts"):
        entries = manifest[kind]
        names = [entry["name"] for entry in entries]
        if not names or len(set(names)) != len(names):
            return f"it names no {kind} or one of them twice"
        for entry in entries:
            digests = [entry["digest"], *entry.get("platforms", {}).values()]
            if not all(DIGEST.fullmatch(digest) for digest in digests):
                return f"{entry['name']} has no full digest"
            if kind == "images" and set(entry["platforms"]) != PLATFORMS:
                return f"{entry['name']} is not for {' and '.join(sorted(PLATFORMS))}"
    return None


def parse(content, version, commit):
    try:
        manifest = json.loads(content)
        named = manifest["version"], manifest["commit"]
        problem = shape_problem(manifest)
    except (ValueError, KeyError, TypeError, AttributeError) as error:
        raise ReleaseError(f"{NAME} is no list of a release: {error!r}") from error
    if named != (version, commit):
        raise ReleaseError(f"{NAME} is of {named[0]} at {named[1]}, not of {version} at {commit}")
    if problem:
        raise ReleaseError(f"{NAME}: {problem}")
    return manifest


def digests(manifest, kind="images"):
    return {entry["name"]: entry["digest"] for entry in manifest[kind]}
