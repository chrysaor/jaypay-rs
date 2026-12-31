"""Measure a disposable shared scan against two independent scans of a fixed public fixture."""

from datetime import datetime, timedelta, timezone
import gzip
import io
import json
import tarfile
import re
import subprocess
import sys
from time import monotonic
from uuid import uuid4

from image_scan import findings
from runtime_intake import revision
from runtime_inventory import require, unique_fields
from runtime_kind import PLATFORM, POLICY, REPO, digest
from runtime_kind_mixed import exercise_expiry
from runtime_notice_recovery import docker
from runtime_plan import exercise, fixture, validate_result

CHILD = "sha256:30e6d35703c578ee703230b9dc87ada2ba958c1928615ac8a674fcbbcbb0f281"
CONFIG = "sha256:44dd6f2230041eede4ee5e792728313e43921b3e46c1809399391535c0c0183b"
ARCHIVE = "7a89d37fcea94e1aab3e57222d06f301afbc019ee5f6fae20cd34d3bfc37a8c0"
IMAGE = REPO + "@" + CHILD
SCANNER = "aquasec/trivy:0.76.2@sha256:8f6bb947dbc528902e11f2f5be52f7b519f6a39d5d148f41166f2040499768fb"


def archive(raw):
    manifest = raw[:528]
    require(digest(manifest) == CHILD)
    spec = json.loads(manifest)
    end = len(manifest) + spec["config"]["size"]
    config, layer = raw[len(manifest):end], raw[end:]
    require(digest(config) == spec["config"]["digest"] == CONFIG)
    require(digest(layer) == spec["layers"][0]["digest"])
    unpacked = gzip.decompress(layer)
    require([digest(unpacked)] == json.loads(config)["rootfs"]["diff_ids"])
    filename = CONFIG[7:] + ".json"
    listing = [dict(Config=filename, RepoTags=[], Layers=["layer.tar"])]
    output = io.BytesIO()
    with tarfile.open(fileobj=output, mode="w") as bundle:
        for path, data in (("manifest.json", json.dumps(listing).encode()), (filename, config), ("layer.tar", unpacked)):
            item = tarfile.TarInfo(path)
            item.size = len(data)
            bundle.addfile(item, io.BytesIO(data))
    require(digest(output.getvalue()) == "sha256:" + ARCHIVE)
    return output.getvalue()


def now():
    return datetime.now(timezone.utc)


def options(packages):
    require(packages in ("os", "os,library"))
    return ["image", "--cache-dir", "/lab/cache", "--cache-backend", "memory", "--offline-scan",
            "--skip-db-update", "--skip-java-db-update", "--skip-check-update", "--quiet",
            "--scanners", "vuln", "--pkg-types", packages, "--format", "json", "--platform", PLATFORM,
            "--input", IMAGE]


def profile(packages):
    return "sha256:" + revision(options(packages))


def compare(result, shared):
    require(result["launches"] == result["accepted"] == (1 if shared else 2))
    require(bool(result["daily_id"]) and bool(result["runtime_id"]))
    require((result["daily_id"] == result["runtime_id"]) == shared)
    left, right = [sorted(findings(result[key]), key=revision) for key in ("daily", "runtime")]
    require(left and left == right)
    return left


def inputs(base):
    check = ('for f in .trivyignore .trivyignore.yaml trivy.yaml trivy.yml; do '
             'test ! -e "$f" && test ! -L "$f" || exit 1; done; '
             'sha256sum "$1" cache/db/trivy.db && cat cache/db/metadata.json')
    info = docker(*base, SCANNER, "-ec", check, "sh", IMAGE, stderr=subprocess.PIPE)
    archive, database, meta = info.split("\n", 2)
    require(archive.split()[0] == ARCHIVE)
    return dict(database="sha256:" + database.split()[0], db=json.loads(meta, object_pairs_hook=unique_fields))


def run(volume):
    require(re.fullmatch(r"jp1021-[a-z0-9]{6}", volume))
    docker("volume", "inspect", volume, stderr=subprocess.PIPE)
    base = ["run", "--rm", "--pull=never", "--network", "none", "--cpus", "1", "--memory", "1g",
            "--volume", volume + ":/lab:ro", "--workdir", "/lab", "--entrypoint", "sh"]
    frozen = inputs(base)
    start = now()
    common = dict(epoch=1, scope="lab/fixture", starts=start.isoformat(), batch=uuid4().hex,
                  deadline=(start + timedelta(minutes=10)).isoformat(), repo=REPO, child=CHILD, config=CONFIG,
                  platform=PLATFORM, variant="v8", scanner=SCANNER.split("@")[1], profile=profile("os"), **frozen)
    daily = fixture(common, "daily")
    runtime = fixture(common, "runtime")
    metrics = []
    attempts = set()
    script = ('trivy "$@" && echo TRIAL >&2 && '
              'cat /sys/fs/cgroup/cpu.stat /sys/fs/cgroup/memory.peak >&2')

    def launch(plan, attempt):
        require(attempt and attempt not in attempts)
        attempts.add(attempt)
        packages = "os" if plan["profile"] == profile("os") else "os,library"
        require(plan in (daily, runtime, dict(runtime, profile=profile("os,library"))))
        require(inputs(base) == frozen)
        began = monotonic()
        proc = subprocess.run(["docker", *base, SCANNER, "-ec", script, "sh", *options(packages)],
                              capture_output=True, check=True, timeout=120)
        elapsed = round(1000 * (monotonic() - began))
        stats = proc.stderr.decode().split("TRIAL\n")[-1].splitlines()
        require(stats[0].startswith("usage_usec ") and inputs(base) == frozen)
        metrics.append((elapsed, int(stats[0].split()[1]) // 1000, int(stats[-1]) // 1048576))
        report = json.loads(proc.stdout, object_pairs_hook=unique_fields)
        require(any(row["Class"] == "os-pkgs" for row in report["Results"]))
        if packages == "os":
            require(all(row["Class"] == "os-pkgs" for row in report["Results"]))
        validate_result(plan, report, now())
        return report

    control = [launch(plan, uuid4()) for plan in (daily, runtime)]
    require(control[0]["CreatedAt"] != control[1]["CreatedAt"])
    result = exercise(daily, runtime, launch, now)
    rows = compare(result, True)
    require(all(sorted(findings(report), key=revision) == rows for report in control))
    separate = exercise(daily, dict(runtime, profile=profile("os,library")), launch, now)
    require(compare(separate, False) == rows and len(metrics) == 5)
    record = dict(name=REPO, digest=CHILD, report=result["runtime"])
    expiry = exercise_expiry(record, POLICY)
    require(exercise_expiry(dict(record, report=control[0]), POLICY) == expiry)
    totals = dict(findings=len(rows), **expiry)
    for label, sample in (("control", metrics[:2]), ("shared", metrics[2:3]), ("split", metrics[3:])):
        totals[label] = dict(launches=len(sample), elapsed_ms=sum(x[0] for x in sample),
                             cpu_ms=sum(x[1] for x in sample), peak_mib=max(x[2] for x in sample))
    return totals


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["archive"]:
            sys.stdout.buffer.write(archive(sys.stdin.buffer.read(4 * 1024 * 1024)))
        else:
            require(not sys.argv[1:])
            print(json.dumps(run(sys.stdin.readline(64).strip()), sort_keys=True))
    except Exception:
        sys.exit("Incomplete shared scan comparison")
