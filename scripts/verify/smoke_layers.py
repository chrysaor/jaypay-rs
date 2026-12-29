import hashlib
import json
import os
from pathlib import Path
import re
import sys
import tarfile

SQLX_FIXTURE = "usr/local/cargo/registry/src/index.crates.io-1949cf8c6b5b557f/sqlx-0.9.1/tests/.env"
SQLX_DIGEST = "289dd9de9ee8b647418f283c05215696464861d6231a7ff721a67912277bc74b"


def require(condition):
    if not condition:
        raise ValueError("Unexpected Smoke dependency cache content")


def digest(path):
    with path.open("rb") as stream:
        result = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
        return result.hexdigest()


def key(root, inputs):
    files = sorted(p for p in (root / "stubs").rglob("*") if p.is_file())
    require(files and (root / "packages").stat().st_size)
    records = [(str(p.relative_to(root)), digest(p)) for p in files]
    records.append(("packages", digest(root / "packages")))
    records.extend((p.name, digest(p)) for p in inputs)
    return hashlib.sha256(json.dumps(["linux/amd64", records]).encode()).hexdigest()


def inspect_layer(path, expected, packages, seen):
    with tarfile.open(path, "r|*") as archive:
        for member in archive:
            name = member.name.removeprefix("./")
            parts = Path(name).parts
            require(not name.startswith("/") and ".." not in parts)
            if not parts or member.isdir():
                continue
            require(parts[0] not in ("source", "skeleton", "service"))
            if name == SQLX_FIXTURE:
                require(member.isfile() and member.size < 65536)
                require(hashlib.sha256(archive.extractfile(member).read()).hexdigest() == SQLX_DIGEST)
                continue
            require(parts[-1] not in (".env", "credentials", "credentials.toml", ".netrc", "id_rsa"))
            require(not name.endswith("/.docker/config.json"))
            if name == "smoke-packages":
                require(member.isfile() and member.size == len(packages))
                require(archive.extractfile(member).read() == packages)
                seen.add(name)
            if parts[0] == "backend" and parts[1:2] != ("target",):
                require(member.isfile() and name in expected)
                original = expected[name]
                require(member.size == original.stat().st_size)
                require(archive.extractfile(member).read() == original.read_bytes())
                seen.add(name)


def check_config(config, manifest):
    layers = config["layers"]
    require(layers and [entry["blob"] for entry in layers] == [entry["digest"] for entry in manifest])
    for index in range(len(layers)):
        visited = set()
        while index != -1:
            require(type(index) is int and 0 <= index < len(layers) and index not in visited)
            visited.add(index)
            index = layers[index].get("parent", 0)
    records = config["records"]
    require(any(record.get("layers") for record in records))
    for record in records:
        require(re.fullmatch("sha256:[0-9a-f]{64}", record["digest"]))
        for result in record.get("layers", []):
            require(0 <= result["layer"] < len(layers))
        for links in record.get("inputs", []):
            for item in links:
                require(0 <= item.get("link", 0) < len(records))


def separate_locks(store, root):
    locks = store / "ingest-locks"
    if not locks.exists():
        return
    require(locks.is_dir() and not locks.is_symlink())
    for path in locks.iterdir():
        require(re.fullmatch("[0-9a-f]{64}", path.name))
        require(path.is_file() and not path.is_symlink())
        info = path.stat()
        require(info.st_size == 0 and info.st_nlink == 1)
    destination = root / "export-ingest-locks"
    require(not destination.exists() and not destination.is_symlink())
    locks.rename(destination)


def audit(store, root, *, export=False):
    require(not store.is_symlink())
    require(not any(p.is_symlink() for p in store.rglob("*")))
    files = {store / "index.json", store / "oci-layout", store / "cache.lock"}

    def blob(desc):
        require(re.fullmatch("sha256:[0-9a-f]{64}", desc["digest"]))
        sha = desc["digest"][7:]
        path = store / "blobs" / "sha256" / sha
        require(path.stat().st_size == desc["size"] and digest(path) == sha)
        files.add(path)
        return path

    manifest, = json.loads((store / "index.json").read_bytes())["manifests"]
    image = json.loads(blob(manifest).read_bytes())
    require(image["config"]["mediaType"] == "application/vnd.buildkit.cacheconfig.v0")
    check_config(json.loads(blob(image["config"]).read_bytes()), image["layers"])
    expected = {"backend/" + str(p.relative_to(root / "stubs")): p
                for p in (root / "stubs").rglob("*") if p.is_file()}
    packages = (root / "packages").read_bytes()
    seen = set()
    for layer in image["layers"]:
        inspect_layer(blob(layer), expected, packages, seen)
    require(expected and packages and seen == set(expected) | {"smoke-packages"})
    if export:
        separate_locks(store, root)
    require(all(p in files for p in store.rglob("*") if not p.is_dir()))
    print("Verified Smoke dependency bytes:", sum(p.stat().st_size for p in files if p.exists()))


if __name__ == "__main__":
    root = Path(os.environ["SMOKE_DIR"])
    operation = sys.argv[1]
    if operation == "key":
        inputs = [Path(p) for p in ("backend/Dockerfile", "backend/skeleton.sh", "backend/.dockerignore",
                                    ".github/workflows/smoke.yml", "scripts/verify/smoke_build.sh",
                                    "scripts/verify/smoke_source.py", "scripts/verify/smoke_layers.py")]
        value = key(root, inputs + [root / "Dockerfile"])
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print("key=" + value, file=output)
    elif operation in ("transfer", "export"):
        audit(root / operation, root, export=operation == "export")
    else:
        sys.exit("Unknown Smoke cache operation")
