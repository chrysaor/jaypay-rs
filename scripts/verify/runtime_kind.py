"""Local replay of two public ARM64 fixtures. Nothing is fetched or installed from the input."""

from datetime import timedelta, timezone
import hashlib
import json
import sys

from image_scan import canonical_image
from runtime_identity import manifest_configs
from runtime_intake import revision, snapshot, target_key
from runtime_inventory import INVALID, LIMIT, require, unique_fields
from runtime_kind_mixed import exercise, exercise_expiry
from runtime_reports import collect_reports, timestamp
from runtime_unlisted import BINDING, INSTANCE, classify, identity as instance_key

REPO = "docker.io/library/alpine"
LISTED = "sha256:02bb6f428431fbc2809c5d1b41eab5a68350194fb508869a33cb1af4444c9b11"
OUTSIDE = "sha256:51b67269f354137895d43f3b3d810bfacd3945438e94dc5ac55fdac340352f48"
PLATFORM = "linux/arm64"
POLICY = '{"exceptions":[]}'


def digest(raw):
    return "sha256:" + hashlib.sha256(raw).hexdigest()


def identity(before, after, repo, index_bytes, manifest_bytes, config_bytes, observed_config):
    try:
        instance_key(before)
        require(before == after and before["running"] is True and after["running"] is True)
        index = json.loads(index_bytes, object_pairs_hook=unique_fields)
        config = json.loads(config_bytes, object_pairs_hook=unique_fields)
        manifest = json.loads(manifest_bytes, object_pairs_hook=unique_fields)
        child = digest(manifest_bytes)
        configs = manifest_configs([manifest_bytes.decode("utf-8")])
        require(configs[child] == digest(config_bytes) == observed_config)
        require(manifest["config"]["size"] == len(config_bytes))
        require(index["schemaVersion"] == 2 and index["mediaType"] in (
            "application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json"))
        match, = [m for m in index["manifests"] if m["digest"] == child]
        require(match["mediaType"] == manifest["mediaType"] and match["size"] == len(manifest_bytes))
        require(all(match["platform"][k] == config[k] for k in ("os", "architecture")))
        require(config["os"] + "/" + config["architecture"] == PLATFORM)
        require(match["platform"].get("variant", "v8") == "v8")
        require(config.get("variant", "v8") == "v8")
        pins = {repo + "@" + digest(index_bytes), repo + "@" + child}
        require(before["image"] in pins and before["imageID"] in pins)
        return child, PLATFORM
    except INVALID:
        raise ValueError("inconsistent instance evidence") from None


def resolve(data, plan):
    targets, observations, proofs = {}, [], []
    seen = set()
    for fixture in data["instances"]:
        require(set(fixture) == {"after", "before", "config", "index", "manifest", "observed_config"})
        row = fixture["before"]
        require(set(row) == set(INSTANCE) | {"image", "imageID", "running"})
        key = instance_key(row)
        require(key not in seen)
        seen.add(key)
        raw = [fixture[k].encode("utf-8") for k in ("index", "manifest", "config")]
        index = digest(raw[0])
        require(index in (LISTED, OUTSIDE))
        config = fixture["observed_config"]
        child, platform = identity(row, fixture["after"], REPO, *raw, config)
        require(targets.setdefault(index, (child, config)) == (child, config))
        pin = REPO + "@" + child
        observations.append(dict(row, image=pin, imageID=pin))
        proofs.append(dict({k: row[k] for k in INSTANCE}, repo=REPO, child=child, platform=platform,
                           config=config, runtime_config=config, **{k: plan[k] for k in BINDING}))
    require(set(targets) == {LISTED, OUTSIDE} and targets[LISTED][0] != targets[OUTSIDE][0])
    require(sorted(key[-1] for key in seen) == sorted(data["expected_instances"]))
    child, config = targets[LISTED]
    target = REPO, child, PLATFORM
    records, gaps = classify(dict(plan, dependencies=[target]), observations, proofs)
    require(records and not gaps)
    return target, config, records


def source(record, target, config, context, now, name):
    require(set(record) == {"db", "digest", "exit_code", "name", "platform", "report"})
    report = record["report"]
    ref = REPO + "@" + target[1]
    require(report["ArtifactName"] == ref)
    require(all(result["Class"] == "os-pkgs" for result in report["Results"]))
    metadata = report["Metadata"]
    require(metadata["ImageID"] == config and metadata["ImageConfig"].get("variant", "v8") == "v8")
    require(isinstance(metadata["RepoDigests"], list) and metadata["RepoDigests"])
    require(all(isinstance(item, str) and item.count("@") == 1 and ":" not in item.partition("@")[0]
                and canonical_image(item) == ref for item in metadata["RepoDigests"]))
    require(timestamp(context["starts"]) <= timestamp(report["CreatedAt"]) <= now)
    normalized = dict(record, report=dict(report, Metadata=dict(metadata, RepoDigests=[ref])))
    reports = collect_reports(dict(reports=[normalized]), {target}, {}, now, [], "0.76.2",
                              {target}, {target[1]: config})
    result = snapshot(reports, {target}, set(), set())
    require(not result["gaps"] and result["findings"])
    return dict(result, source=name, batch="lab", history_complete=True, binding=context)


def run(data):
    require(set(data) == {"instances", "expected_instances", "daily", "runtime", "cluster", "namespace",
                          "starts", "deadline", "evaluated"})
    now = timestamp(data["evaluated"])
    start, end = timestamp(data["starts"]), timestamp(data["deadline"])
    require(now.utcoffset() == timedelta(0) and start <= now < end and start.astimezone(timezone.utc).date() == now.date())
    plan = dict(scope="primary", environment="lab", cluster=data["cluster"], namespace=data["namespace"],
                repository="example/repo", batch="lab", release_revision=revision([]),
                dependency_revision=revision([LISTED]), release_complete=True, dependency_complete=True,
                observations_complete=True, releases=[], indexes={}, origins=["docker.io"])
    target, config, observations = resolve(data, plan)
    keys = [target_key(target)]
    context = dict(repository=plan["repository"], environments=["lab"], approved="fixture",
                   release=[], dependencies=keys, catalog=[], references={}, policy=revision([]),
                   environment_links={"lab": "private-fixture/inventory"}, date=now.date().isoformat(),
                   starts=data["starts"], deadline=data["deadline"], expected=dict(daily=keys, runtime=keys),
                   **{k: plan[k] for k in ("scope", "cluster", "namespace", "release_revision", "dependency_revision")})
    require(timestamp(data["daily"]["report"]["CreatedAt"]) != timestamp(data["runtime"]["report"]["CreatedAt"]))
    require(data["daily"]["db"] == data["runtime"]["db"])
    daily, runtime = [source(data[k], target, config, context, now, k) for k in ("daily", "runtime")]
    totals = exercise(daily, runtime, observations, now, POLICY)
    return dict(totals, **exercise_expiry(data["runtime"], POLICY))


if __name__ == "__main__":
    try:
        raw = sys.stdin.buffer.read(LIMIT + 1)
        require(len(raw) <= LIMIT)
        result = run(json.loads(raw, object_pairs_hook=unique_fields))
        require(all(type(value) is int for value in result.values()))
        print(json.dumps(result, sort_keys=True))
    except Exception:
        sys.exit("Incomplete or inconsistent local kind rehearsal")
