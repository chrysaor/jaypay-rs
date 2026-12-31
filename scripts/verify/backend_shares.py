import glob
import json
import os
import re
import sys
from datetime import datetime, timezone

TIMINGS = os.path.join("scripts", "verify", "backend-timings.json")


class Refused(Exception):
    pass


def test_binaries(root, crate):
    folder = os.path.join(root, "backend", "services", crate, "tests")
    return sorted(os.path.splitext(os.path.basename(path))[0] for path in glob.glob(os.path.join(folder, "*.rs")))


def once(pairs):
    seen = {}
    for name, value in pairs:
        if name in seen:
            raise Refused(f"{name} is measured twice in {TIMINGS}")
        seen[name] = value
    return seen


def read_timings(root):
    with open(os.path.join(root, TIMINGS), encoding="utf-8") as file:
        return json.load(file, object_pairs_hook=once)


def share_of(share):
    found = re.fullmatch(r"([1-9][0-9]*)/([1-9][0-9]*)", share)
    if not found or int(found.group(1)) > int(found.group(2)):
        raise Refused(f"{share} is no share, send k/n with k from 1 to n")
    return int(found.group(1)), int(found.group(2))


def targets(root, share, crates):
    index, count = share_of(share)
    if len(crates) != 1:
        raise Refused(f"a share names one crate, not {' '.join(crates)}")
    crate = crates[0]
    timings = read_timings(root)
    if crate not in timings:
        raise Refused(f"{crate} has no timings in {TIMINGS}")
    measured = timings[crate]
    binaries = test_binaries(root, crate)
    for name, seconds in sorted(measured.items()):
        if name not in binaries:
            raise Refused(f"{name} has a measured time for {crate}, and {crate} has no tests/{name}.rs")
        if isinstance(seconds, bool) or not isinstance(seconds, (int, float)) or seconds < 0:
            raise Refused(f"the time of {name} is no number of seconds")
    if len(binaries) < count:
        raise Refused(f"{crate} has {len(binaries)} test binaries, too few for {count} shares")
    loads = [0] * count
    placed = [[] for _ in range(count)]

    def load(share):
        return loads[share], len(placed[share]), share

    for name in sorted((name for name in binaries if name in measured), key=lambda name: (-measured[name], name)):
        least = min(range(count), key=load)
        placed[least].append(name)
        loads[least] += measured[name]
    order = sorted(range(count), key=load)
    for index_in_round, name in enumerate(name for name in binaries if name not in measured):
        assigned = order[index_in_round % count]
        placed[assigned].append(name)
        print(f"backend-shares: {name} has no measured time in {TIMINGS}, so it runs in the share {assigned + 1}/{count}", file=sys.stderr)
    found = [arg for name in placed[index - 1] for arg in ("--test", name)]
    return ["--lib", "--bins"] + found if index == 1 else found


STAMP = re.compile(r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(\.\d+)?Z")


def stamp(line):
    found = STAMP.search(line)
    if not found:
        return None
    return datetime.fromisoformat(found.group(1)).replace(tzinfo=timezone.utc).timestamp() + float(found.group(2) or 0)


def measured(log):
    starts, durations = [], []
    elapsed, running, since = {}, None, None
    for line in log.splitlines():
        at = stamp(line)
        if at is None:
            continue
        started = re.search(r"Running (?:tests/(\S+)\.rs|unittests )", line)
        result = "test result:" in line
        if not (started or "Doc-tests" in line or result):
            continue
        if running:
            elapsed[running] = round(at - since)
        if result:
            duration = re.search(r"finished in (\d+(?:\.\d+)?)s", line)
            durations.append(round(float(duration.group(1))) if duration else None)
            running = None
        else:
            running, since = (started.group(1) if started else None), at
            starts.append(running)
    if any(seconds is not None for seconds in durations):
        if len(starts) != len(durations) or None in durations:
            return {}
        return {name: seconds for name, seconds in zip(starts, durations) if name}
    return elapsed


def measure(root, crate, logs):
    times = {}
    for path in logs:
        with open(path, encoding="utf-8", errors="replace") as file:
            times.update(measured(file.read()))
    binaries = test_binaries(root, crate)
    timings = read_timings(root)
    kept = timings.get(crate, {})
    timings[crate] = {name: times.get(name, kept.get(name)) for name in binaries if name in times or name in kept}
    for name in binaries:
        if name not in times:
            print(f"backend-shares: no log ran {name}, so it keeps {'the time it had' if name in kept else 'no measured time'}", file=sys.stderr)
    with open(os.path.join(root, TIMINGS), "w", encoding="utf-8") as file:
        json.dump(timings, file, indent=2, sort_keys=True)
        file.write("\n")


def main():
    try:
        if sys.argv[1] == "measure":
            measure(sys.argv[2], sys.argv[3], sys.argv[4:])
        else:
            print(" ".join(targets(sys.argv[1], sys.argv[2], sys.argv[3:])))
    except Refused as refused:
        print(f"backend-shares: {refused}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
