import hashlib
import json
import unittest
from copy import deepcopy
from unittest.mock import patch

import runtime_kind
import runtime_kind_mixed

from runtime_inventory import INVALID
from runtime_kind import REPO, identity, source
from runtime_unlisted import classify
from test_runtime_inventory import AMD, ARM
from test_runtime_reports import FIXED, NOW, scan
from test_runtime_unlisted import NEW, inputs


def encode(value):
    return json.dumps(value, separators=(",", ":")).encode()


def digest(blob):
    return "sha256:" + hashlib.sha256(blob).hexdigest()


def descriptor(kind, blob):
    return dict(mediaType="application/vnd.oci.image." + kind, size=len(blob), digest=digest(blob))


def evidence(platform="arm64", extra=False, manifest_size=0, config_size=0, label="fixture"):
    config = encode(dict(os="linux", architecture="arm64", config=dict(Labels=dict(fixture=label))))
    config_ref = descriptor("config.v1+json", config)
    config_ref["size"] += config_size
    manifest = encode(dict(schemaVersion=2, mediaType="application/vnd.oci.image.manifest.v1+json",
                           config=config_ref, layers=[descriptor("layer.v1.tar+gzip", b"layer")]))
    child = descriptor("manifest.v1+json", manifest)
    child["size"] += manifest_size
    child["platform"] = dict(os="linux", architecture=platform)
    entries = [child, child] if extra else [child]
    index = encode(dict(schemaVersion=2, mediaType="application/vnd.oci.image.index.v1+json", manifests=entries))
    row = dict(uid="pod", kind="containers", name="scan", containerID="containerd://" + "f" * 64,
               image=NEW + "@" + digest(manifest), imageID=NEW + "@" + digest(index), running=True)
    return row, dict(row), NEW, index, manifest, config, digest(config)


class KindIdentity(unittest.TestCase):
    def test_resolve_index_or_child_without_adding_a_catalog_entry(self):
        before, _, repo, index, manifest, config, observed = evidence()
        slot, _, proofs = inputs()
        child = digest(manifest)
        proof = dict(proofs[0], uid=before["uid"], name=before["name"], child=child, config=observed,
                     runtime_config=observed)
        for pin in (digest(index), child):
            for status in (digest(index), child):
                with self.subTest(pin=pin, status=status):
                    row = dict(before, image=repo + "@" + pin, imageID=repo + "@" + status)
                    result = identity(row, dict(row), repo, index, manifest, config, observed)
                    self.assertEqual(result, (child, "linux/arm64"))
                    resolved = repo + "@" + result[0]
                    normalized = dict(row, image=resolved, imageID=resolved)
                    records, gaps = classify(slot, [normalized], [proof])
                    self.assertEqual(gaps, [])
                    self.assertEqual([r["target"] for r in records], [before["image"] + "/linux/arm64"])

    def test_refuse_replaced_or_stopped_instance(self):
        before, after, *rest = evidence()
        for change in (dict(uid="replacement"), dict(name="other"), dict(kind="initContainers"),
                       dict(containerID="containerd://" + "0" * 64), dict(running=False), dict(running=1),
                       dict(image=after["imageID"]), dict(imageID=after["image"])):
            with self.subTest(change=change), self.assertRaises(ValueError):
                identity(before, dict(after, **change), *rest)

    def test_refuse_bad_pins_even_if_both_observations_match(self):
        before, _, *rest = evidence()
        for change in (dict(image=NEW + ":latest"), dict(image=NEW + "@" + rest[-1]),
                       dict(imageID=NEW + "@" + rest[-1]), dict(imageID="other.example/" + before["imageID"]),
                       dict(image="other.example/" + before["image"]), dict(running=False), dict(containerID="")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                row = dict(before, **change)
                identity(row, dict(row), *rest)

    def test_refuse_reencoded_or_swapped_evidence(self):
        args = evidence()
        for position in (3, 4, 5, 6):
            with self.subTest(position=position), self.assertRaises(ValueError):
                changed = list(args)
                changed[position] = digest(b"other") if position == 6 else args[position] + b" "
                identity(*changed)

    def test_refuse_ambiguous_or_inconsistent_descriptor(self):
        for change in (dict(extra=True), dict(platform="amd64"), dict(manifest_size=1), dict(config_size=1)):
            with self.subTest(change=change), self.assertRaises(ValueError):
                identity(*evidence(**change))


class KindSource(unittest.TestCase):
    def setUp(self):
        self.target = (REPO, ARM, "linux/arm64")
        self.ref = REPO + "@" + ARM
        self.config = digest(b"arm64 configuration")
        self.record = dict(scan(ARM, "arm64"), name=REPO)
        self.report = self.record["report"]
        self.report.update(ArtifactName=self.ref, CreatedAt="2026-12-28T00:05:00Z")
        self.metadata = self.report["Metadata"]
        self.metadata.update(ImageID=self.config, RepoDigests=[self.ref])
        self.report["Results"][0]["Vulnerabilities"] = [FIXED]
        self.context = {"starts": "2026-12-28T00:00:00Z"}

    def read(self, name="runtime"):
        return source(self.record, self.target, self.config, self.context, NOW, name)

    def test_trivy_digest_aliases_preserve_the_pinned_child(self):
        key = self.ref + "/linux/arm64"
        for name in ("daily", "runtime"):
            for repo in ("alpine", REPO):
                with self.subTest(name=name, repo=repo):
                    self.metadata["RepoDigests"] = [repo + "@" + ARM]
                    result = self.read(name)
                    self.assertEqual(result["source"], name)
                    self.assertEqual(result["covered"], [key])
                    self.assertEqual(result["findings"], [(key, FIXED["VulnerabilityID"], FIXED["PkgName"])])
                    self.assertEqual(result["gaps"], [])
                    self.assertEqual(self.metadata["RepoDigests"], [repo + "@" + ARM])

    def test_swapped_config_or_digest_never_proves_coverage(self):
        for changes in (dict(ImageID=digest(b"other config")), dict(RepoDigests=[]),
                        dict(RepoDigests=["alpine@" + AMD]), dict(RepoDigests=["alpine:latest@" + ARM]),
                        dict(RepoDigests=[self.ref, "other.example/alpine@" + ARM]),
                        dict(RepoDigests={self.ref: True}),
                        dict(ImageConfig=dict(os="linux", architecture="arm64", variant="v7")),
                        dict(ImageConfig=dict(os="linux", architecture="arm64", variant=None)),
                        dict(ImageConfig=dict(os="linux", architecture="amd64"))):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.report["Metadata"] = dict(self.metadata, **changes)
                self.read()

    def test_language_packages_cannot_replace_the_os_scan(self):
        self.report["Results"][0]["Class"] = "lang-pkgs"
        with self.assertRaises(ValueError):
            self.read()

    def test_other_repository_or_wrong_scan_window(self):
        for changes in (dict(ArtifactName="other.example/alpine@" + ARM), dict(ArtifactName="alpine@" + ARM),
                        dict(CreatedAt="2026-12-27T23:59:59Z"), dict(CreatedAt="2026-12-28T00:15:01Z")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.record["report"] = dict(self.report, **changes)
                self.read()

    def test_stale_or_missing_database(self):
        database = self.record["db"]
        for db in (None, dict(database, NextUpdate=NOW.isoformat()), dict(database, UpdatedAt=NOW.isoformat())):
            with self.subTest(db=db), self.assertRaises(ValueError):
                self.record["db"] = db
                self.read()

    def test_missing_report_or_failed_scanner(self):
        for record in (dict(self.record, exit_code=1), dict(self.record, report=None), {}):
            with self.subTest(), self.assertRaises(INVALID):
                self.record = record
                self.read()


def instance(uid):
    before, _, _, index, manifest, config, observed = evidence(label=uid)
    row = dict(before, uid=uid, containerID="containerd://" + hashlib.sha256(uid.encode()).hexdigest(),
               image=REPO + "@" + digest(manifest), imageID=REPO + "@" + digest(index))
    return dict(before=row, after=dict(row), index=index.decode(), manifest=manifest.decode(),
                config=config.decode(), observed_config=observed)


class KindEnvelope(unittest.TestCase):
    def setUp(self):
        self.listed, self.outside = instance("listed"), instance("outside")
        child = digest(self.listed["manifest"].encode())
        self.key = REPO + "@" + child + "/linux/arm64"

        def result(created):
            record = dict(scan(child, "arm64"), name=REPO)
            report = record["report"]
            report.update(ArtifactName=REPO + "@" + child, CreatedAt=created, ReportID="PRIVATE-CANARY")
            report["Metadata"].update(ImageID=self.listed["observed_config"], RepoDigests=["alpine@" + child])
            report["Results"][0]["Vulnerabilities"] = [FIXED]
            return record

        instances = [self.listed, self.outside]
        self.data = dict(instances=instances, expected_instances=[item["before"]["containerID"] for item in instances],
                         starts="2026-12-28T00:00:00Z", evaluated=NOW.isoformat(), deadline="2026-12-28T01:00:00Z",
                         cluster="cluster", namespace="namespace", daily=result("2026-12-28T00:01:00Z"),
                         runtime=result("2026-12-28T00:05:00Z"))
        self.enterContext(patch.multiple(runtime_kind, LISTED=digest(self.listed["index"].encode()),
                                        OUTSIDE=digest(self.outside["index"].encode())))
        self.enterContext(patch("socket.socket.connect", side_effect=AssertionError))
        self.enterContext(patch("subprocess.Popen", side_effect=AssertionError))
        self.exercise = self.enterContext(patch.object(runtime_kind, "exercise", return_value={"common": 1}))
        self.enterContext(patch.object(runtime_kind, "exercise_expiry", return_value={"expired": 1}))

    def rejected(self, data):
        with self.assertRaises(INVALID):
            runtime_kind.run(data)
        self.exercise.assert_not_called()

    def test_only_normalized_evidence_reaches_the_mixed_batch(self):
        self.assertEqual(runtime_kind.run(self.data), {"common": 1, "expired": 1})
        daily, runtime, observations, _, _ = self.exercise.call_args.args
        self.assertEqual(daily["covered"], [self.key])
        self.assertEqual(runtime["covered"], [self.key])
        self.assertEqual(daily["binding"], runtime["binding"])
        self.assertEqual(runtime["inventory"], [])
        self.assertEqual(len(observations), 1)
        self.assertEqual(observations[0]["uid"], "outside")
        self.assertEqual(observations[0]["target"], self.outside["before"]["image"] + "/linux/arm64")
        self.assertNotIn("PRIVATE-CANARY", json.dumps([daily, runtime, observations]))

    def test_expected_instances_are_exact_even_with_both_children_present(self):
        ids = self.data["expected_instances"]
        for expected in (ids + ["containerd://" + "0" * 64], ids[1:], ids + ids[:1]):
            self.rejected(dict(self.data, expected_instances=expected))
        self.rejected(dict(self.data, instances=self.data["instances"] + [self.listed], expected_instances=ids + ids[:1]))
        self.rejected(dict(self.data, instances=[self.listed], expected_instances=ids[:1]))

    def test_stale_or_replaced_evidence_stops_before_delivery(self):
        self.rejected(dict(self.data, evaluated=self.data["deadline"]))
        self.rejected(dict(self.data, runtime=self.data["daily"]))
        self.outside["after"]["uid"] = "replacement"
        self.rejected(self.data)

    def test_slot_uses_the_utc_date_of_the_start(self):
        self.rejected(dict(self.data, starts="2026-12-28T08:59:00+09:00"))
        runtime_kind.run(dict(self.data, starts="2026-12-27T19:00:00-05:00"))
        self.exercise.assert_called_once()

    def test_different_findings_cannot_drive_expiry(self):
        self.exercise.side_effect = runtime_kind_mixed.exercise
        self.data["runtime"]["report"]["Results"][0]["Vulnerabilities"].append(dict(FIXED, PkgName="other"))
        with patch.object(runtime_kind_mixed, "postgres", side_effect=AssertionError), self.assertRaises(ValueError):
            runtime_kind.run(self.data)

    def test_reformatted_timestamp_is_not_an_independent_scan(self):
        self.data["runtime"]["report"]["CreatedAt"] = "2026-12-28T09:01:00+09:00"
        self.rejected(self.data)

    def test_untrusted_envelope_fields_are_rejected(self):
        for section in (None, "daily", "runtime", "instances"):
            with self.subTest(section=section):
                changed = deepcopy(self.data)
                if section == "instances":
                    changed["instances"][1]["raw"] = "PRIVATE-CANARY"
                else:
                    (changed[section] if section else changed)["inventory"] = ["forged"]
                self.rejected(changed)

    def test_different_database_snapshots_never_reach_the_store(self):
        self.exercise.side_effect = runtime_kind_mixed.exercise
        self.data["runtime"]["db"]["UpdatedAt"] = "2026-12-27T22:00:00Z"
        with patch.object(runtime_kind_mixed, "postgres", side_effect=AssertionError), self.assertRaises(ValueError):
            runtime_kind.run(self.data)
