import glob
import json
import os
import sys

HALVES = os.path.join("scripts", "verify", "backend-halves.json")


class Refused(Exception):
    pass


def test_binaries(root, crate):
    folder = os.path.join(root, "backend", "services", crate, "tests")
    return sorted(os.path.splitext(os.path.basename(path))[0] for path in glob.glob(os.path.join(folder, "*.rs")))


def targets(root, half, crates):
    if half not in ("first", "second"):
        raise Refused(f"{half} is no half, send first or second")
    if len(crates) != 1:
        raise Refused(f"a half names one crate, not {' '.join(crates)}")
    crate = crates[0]
    with open(os.path.join(root, HALVES), encoding="utf-8") as file:
        halves = json.load(file)
    if crate not in halves:
        raise Refused(f"{crate} has no list in {HALVES}")
    listed = sorted(halves[crate])
    binaries = test_binaries(root, crate)
    for name in listed:
        if name not in binaries:
            raise Refused(f"{name} is on the list of {crate}, and {crate} has no tests/{name}.rs")
    rest = [name for name in binaries if name not in listed]
    if not rest:
        raise Refused(f"the list of {crate} names every test binary, and the first half would run none")
    if half == "second":
        return [arg for name in listed for arg in ("--test", name)]
    return ["--lib", "--bins"] + [arg for name in rest for arg in ("--test", name)]


def main():
    try:
        print(" ".join(targets(sys.argv[1], sys.argv[2], sys.argv[3:])))
    except Refused as refused:
        print(f"backend-halves: {refused}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
