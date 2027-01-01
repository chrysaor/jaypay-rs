# Rehearse a running image inventory

Use `make runtime-image-inventory` with synthetic data only. This offline comparison reads one UTF-8 JSON object of at most 4 MiB from standard input. It contacts no cluster or registry, performs no vulnerability scan and sends no notification. Never provide real Pod lists, credentials or production identifiers.

## Check the inactive Operator chart

From the repository root, run `make runtime-image-operator`. The command obtains the pinned chart if needed, checks its checksum and renders it locally with Helm in a container without network access. The [example values](../../deploy/examples/trivy-operator/values.json) are inputs to this check only. Keep them out of GitOps.

Expect a successful local check with `installation` set to `blocked`, three aggregate roles, 12 CRDs and zero operator replicas. The render also contains one metrics service. Never apply the raw render. The [decision record](../decisions/archive/0.23.0/0295-rehearse-trivy-operator-before-installation.md) explains why the roles prevent installation and what to verify in a future trial.

## Try two platforms

Run from the repository root. The [fixture](../../scripts/verify/test_runtime_inventory.py) supplies two replicas on amd64 and one on arm64.

```sh
PYTHONPATH=scripts/verify python3 - <<'PY' | make runtime-image-inventory
import json
from test_runtime_inventory import fixture

data = fixture()
print(json.dumps(data))
PY
```

Expect three observations, two potential scan targets and zero discrepancies. To simulate missing evidence, put `data["descriptors"].pop()` before the print. The last replica becomes unresolved. The other two still share one target. Restore the descriptor and repeat to recover the original counts.

## Compare two snapshots during a rollout

Run `make runtime-image-rollout` from the repository root. The built-in exercise uses synthetic Dev data with a replacement Pod, a restart, an unlisted image and a short job that runs between snapshots.

Expect two snapshots, 3,014 bytes of compact synthetic PodList pages, six running container observations, three distinct scan targets, one unlisted image and one unexpected image. The independent short-job fixture adds one `missed_targets` count because its target appears in neither snapshot. The two supplied pages are complete, but complete pages only describe what was running when each was taken. The byte count measures the two synthetic pages only.

## Supply the records

- Set `environment` to `dev` and `namespaces` to `["dev"]`. This trial requires a single complete PodList in `pages`, marked with its namespace and resource version. Retry the entire collection after an incomplete page. Never remove a continuation token to make a page pass.
- Match declared containers to their statuses by name within each Pod UID and container kind. Include running init and ephemeral containers. Terminated instances do not count as running. A waiting container or missing status leaves a gap.
- Supply `approved` as the intended version. Project `releases` from trusted release history with each version and its image names, index digests and amd64 and arm64 platform digests. Provide `third_party` as a list of immutable repository, child digest and platform records. Set `history_complete` only if the history covers the comparison.
- Provide independent `descriptors` with name, digest and platform for each child. Use linux/amd64 or linux/arm64. A repository-qualified image ID must identify a child. A tag, config ID or index alone cannot do so. This rehearsal trusts the supplied records and cannot verify signatures or SBOM attestations.

## Read the counts

The command prints counts only. An incomplete result or a discrepancy exits unsuccessfully. A complete inventory describes coverage of the supplied data. It gives no assurance that an image is safe.

| Field | Meaning and response |
| --- | --- |
| `observations` | Running container records. Keep replica counts separate from scan work. |
| `scan_targets` | Distinct known combinations of repository, platform manifest digest and platform. No scan has run. |
| `unlisted` | A known repository has a resolved child outside the supplied complete lists. Check the source privately. |
| `unresolved` | Missing or inconsistent evidence, an untrusted repository or invalid input. Recollect before attributing a release. |
| `ambiguous` | Several releases share the same child. Do not choose an exception by matching that child alone. |
| `unexpected` | A known image or its pinned index disagrees with the approved release. Review the deployment record. |

Counts can overlap. No observations or incomplete history also prevent complete coverage. An invalid document can invalidate the whole comparison. See [decision 0266](../decisions/archive/0.23.0/0266-rehearse-running-image-matches-offline.md) and the [remaining controls](../models/runtime-images.md) before considering a live trial.

## Check the evidence for a running release

Use `make runtime-image-evidence` to compare the inventory with a synthetic list of successful checks. This rehearsal trusts the supplied records. It cannot authenticate a signer, inspect a signature or establish which commit built an image.

```sh
PYTHONPATH=scripts/verify python3 - <<'PY' | make runtime-image-evidence
import json
from test_runtime_evidence import evidence_fixture

data = evidence_fixture()
print(json.dumps(data))
PY
```

Expect two scan targets and zero `missing_attestations`. Insert `data["attestations"].pop()` before the print and run again. One check is missing and the command fails. Restore the record to repeat the first result.

Each item of `attestations` has four fields. Use the release `version`, the full repository `name`, the subject `digest` and the `predicate` URI from the [release checks](../../scripts/release/release_publication.py). For each uniquely matched release image, supply provenance for the index and both CycloneDX and SPDX records for each running child. The example needs five records. Replicas and repeated records do not change the count.

Only JayPay releases contribute to this count. A third-party image cannot supply release evidence. When no release can be identified, several releases share a child or input is incomplete, check the coverage fields before interpreting a zero. Send these records only to the evidence command. The inventory and notice commands reject them.

## Compare daily and running image findings

Run `make runtime-image-notices` for an offline comparison of one synthetic batch. It accepts the inventory above plus two required arrays, `daily` and `runtime`. Use only synthetic findings after applying the appropriate exception policy for each source. The public count files lack the private keys needed for this comparison.

Each record needs `name`, `digest` and `platform` from the trusted catalog, a boolean `error` and a `blocked` list of advisory ID and package pairs. Provide a runtime record for every resolved running target, including a successful scan with no findings. An extra runtime record for a target outside the snapshot makes the comparison incomplete and contributes no findings. An empty daily list means no daily records were supplied. It cannot prove the daily job ran.

```sh
PYTHONPATH=scripts/verify python3 - <<'PY' | make runtime-image-notices
import json
from test_runtime_inventory import fixture

data = fixture()
amd, arm = [entry | dict(error=False, blocked=[]) for entry in data["descriptors"]]
amd["blocked"] = [dict(id="ADV-1", package="example")]
data.update(daily=[amd], runtime=[amd, amd, arm])
print(json.dumps(data))
PY
```

Expect one blocking finding, one shared finding and zero runtime-only findings. The command exits unsuccessfully because the finding still blocks. Identical retries and replicas count once. A change to repository, child digest, platform, advisory or package produces a distinct finding. A scan failure counts once per source and target in `scan_errors` and leaves the comparison incomplete. A malformed record marks the comparison incomplete. Valid records in the same batch still contribute to the totals. Review missing evidence, malformed records and conflicting repeats before trying a fresh batch.

Only totals leave the command. It never posts a message or creates an issue. Batch counts cannot establish whether a previous run reached GitHub or Discord. Keep the live publisher separate until concurrent writers and lost replies can be reconciled.


## Compare supplied Trivy reports

Run `make runtime-image-reports` with a synthetic Dev inventory in one JSON object of at most 4 MiB. Add the normalized `daily` array described above and a `reports` array in place of `runtime`. Each record identifies a target by `name`, child `digest` and `platform` and supplies an integer `exit_code`. Use fixtures that contain only synthetic identifiers and findings.

- For a successful scan, set `exit_code` to zero, omit `failure` and supply `db` metadata and a sanitized Trivy `report`. Use vulnerability output from the standalone Trivy version pinned in the Makefile. The JSON report must use schema version 2, identify the repository and child digest, explicitly name the platform and include an OS or language package result.
- Supply vulnerability DB metadata schema version 2. Include timezone offsets in timestamps. The required order is database `UpdatedAt`, report `CreatedAt` and current UTC time, allowing equality between those three. The database `NextUpdate` must be later than the current time.
- The comparison applies `image-exceptions.json` on the current UTC date. A release image must match only the approved release to use the policy. Missing reports, mismatches, conflicting repeats and scan errors prevent a complete result. Identical repeats count once. The same rules apply to malformed daily records and valid findings in [the notice comparison](#compare-daily-and-running-image-findings).
- A successful exit requires complete evidence, zero blocked findings and zero unused exceptions. The output contains totals only, including findings without a fix. The supplied data cannot establish who ran the scanner, which DB it used or whether a notification was delivered.

### Read coverage and recover an incomplete batch

A failed scan record uses a nonzero integer `exit_code`. Set `failure` to `"database"` for a known vulnerability database failure. Omit `failure` for a general scanner failure.

| Output | Meaning |
| --- | --- |
| `scan_targets` | Distinct targets in the inventory, grouped by repository, child digest and platform |
| `covered_targets` | Targets with valid report evidence and no failures or conflicting reports in this batch, including successful scans that found vulnerabilities |
| `missing_reports` | Targets with no matching scan record |
| `db_errors` | Targets with a reported database failure or missing, invalid or stale database metadata on a supplied report |
| `scanner_errors` | Targets with a nonzero exit code and no explicit failure reason |
| `invalid_reports` | Targets with malformed or mismatched scan evidence, or conflicting valid reports |

Each reason counts distinct targets. One target can contribute to more than one reason while adding only one to `scan_errors`. Unmatched runtime records and daily scan failures also increase `scan_errors` without reducing runtime coverage. Conflicting or unlisted daily records can make `complete` false even when `scan_errors` is zero. Valid findings still count when other records for the same target fail.

Inspect the source evidence for each gap. Restore database access or freshness for database failures, and correct scanner or report errors before rerunning. Compare a new complete batch against its matching inventory. A successful retry in the original batch leaves its earlier failure visible.

### Resolve an index reported by containerd

If a running container's `imageID` names an approved release index, add both `identities` and `manifests` to the report comparison input. The Pod spec must pin that index or the resolved child.

- Each `identities` entry has the Pod `uid`, the container `kind` (`containers`, `initContainers` or `ephemeralContainers`), its `name`, its complete `containerID` from Pod status, and the `config` digest observed for that instance via the container runtime. Supply one entry per running instance that needs index resolution.
- The `manifests` array contains the original UTF-8 JSON strings of both platform manifests for each index being resolved. Preserve the bytes, including whitespace. The checker verifies the SHA-256 digest against the release catalog and accepts OCI image manifests and Docker schema 2 image manifests with their corresponding config and layer types. Exactly one child config must match the runtime config digest.
- For the resolved child, the standalone report must name the exact repository and child in `ArtifactName` and `Metadata.RepoDigests`, and the matched config digest in `Metadata.ImageID`. The platform and database checks above still apply.

Missing, stale, duplicate or conflicting evidence prevents a complete result. This offline comparison trusts the supplied Pod snapshot, runtime observations and release catalog. It provides no collector or authenticated provenance.

Replay the index match with the fixed-clock fixture.

```sh
make -f - <<'MAKE'
check:
	PYTHONPATH=scripts/verify python3 -m unittest test_runtime_identity.RuntimeIdentity.test_index_or_child_pin_with_runtime_config
MAKE
```

Expect one scan target for each pin variant and a complete comparison.

## Rehearse deduplicating issue and alert delivery

Run `make runtime-image-delivery` to replay six synthetic Trivy reports with matching daily evidence.

```json
{"alerts": 1, "blocked": 49, "issues": 1, "pending": 0, "rows": 294}
```

The 294 runtime rows reduce to 49 blocking findings shared with the daily scan. The counts record one simulated issue and one simulated alert with no pending attempts.

Only accepted batches contribute to these totals. Check the original report comparison for missing scans and for findings in incomplete batches.

The rehearsal keeps claims in memory in one process. It allows one issue per category and one alert per category and batch once the issue is confirmed. The release and third-party categories have separate claims. An incomplete or conflicting replay of a batch already accepted holds further claims for that batch.

An uncertain delivery stays pending until the attempt is confirmed or both non-delivery and the end of the original sender's ability to deliver are established. The command prints aggregate counts and simulates confirmation locally. See the [delivery model](../models/runtime-images.md#recover-a-notification-attempt) for the recovery rules and prerequisites for a live publisher.

## Rehearse durable notice recovery

Run `make runtime-image-recovery` with Docker available. The command uses the pinned PostgreSQL 18 image in a disposable container with networking disabled and temporary storage. It uses synthetic evidence and simulated provider calls without live credentials.

The rehearsal assumes trusted batch identifiers and one open episode per repository and category. A confirmed issue permits an alert for an eligible batch. Concurrent workers share the database and commit the dispatch before the simulated provider records an effect. A receipt must match the attempt, its generation, provider and destination, and name the external object. A missing receipt or an unconfigured alert destination leaves the attempt pending. A held issue reservation blocks another issue across batches until authoritative absence and fencing of the old sender permit retirement.

Expect `simulated_issues` and `simulated_alerts` to be one each after racing workers on the issue and the same batch alert. One subsequent batch lacks an alert destination and another loses the dispatch commit reply. Both attempts remain pending, so `pending_before_restore` is two. Expect `restore_disabled` to be true after switching to an earlier snapshot. The command reports the rehearsal duration in `elapsed_ms`. The simulated provider tracks effects separately from PostgreSQL and stays disabled after the snapshot restore, including after a new database generation is assigned.

For future live recovery, stop sends outside the restored database, reconcile against authoritative provider evidence and verify that old senders cannot deliver before re-enabling. A timed-out send stays pending until a receipt is verified or authoritative absence and the end of the old sender's ability to deliver are both proven. See the [pilot decision](../decisions/archive/0.23.0/0297-rehearse-durable-claims-for-image-notices.md).


## Rehearse daily and runtime evidence intake

Run `make runtime-image-intake` with Docker available. This offline rehearsal uses the disposable PostgreSQL 18 container from [durable notice recovery](#rehearse-durable-notice-recovery), synthetic daily and runtime reports, and a simulated provider. The fixtures supply trusted batch identity, expected targets, release and policy context, and a collection deadline. The command takes no live reports or credentials.

A batch seals after both sources cover their expected targets with consistent evidence. Expiry holds a batch even when neither source arrived. Incomplete scans or a conflicting source replay hold further finding claims, including after a batch seals. A held batch retains valid findings. Health and verified unlisted image signals can still qualify independently. Recover incomplete collection in a fresh batch. A stopped issue episode stays blocked pending reconciliation.

Expect `runtime_rows` to be 294 and `findings` to be 49. The fixture deduplicates by repository, child digest, platform, advisory and package. Expect `issues` and `alerts` to be one each after reopening claim state from another process. The command also prints `elapsed_ms`. See the [durable claims decision](../decisions/archive/0.23.0/0297-rehearse-durable-claims-for-image-notices.md).

## Rehearse image scan health alerts

Run `make runtime-image-health` with Docker available. The command uses synthetic scan schedules and reports, the disposable PostgreSQL container from [durable notice recovery](#rehearse-durable-notice-recovery), and a simulated provider.

The sweep checks each due batch against the expected schedule, including a batch that never started. Late evidence preserves the original missing source reasons. The rehearsal also checks that Trivy database failures and scanner failures retain separate reasons, and that the observer detects missing work when the sweep still reports progress.

Expect `issues` to be 1 and `alerts` to be 2. Two held batches share a simulated security issue and each receives one alert. The completed batch adds no alert. `detection_ms` measures the first sweep that recovers missing work. `recovery_ms` measures the subsequent replay and reconciliation exercise. Both durations describe the local fixture under test.

### Rehearse Pod watch recovery

The same command exercises a single watch reader with synthetic Pod events. Each batch starts at the resource version of a trusted list. Disposable PostgreSQL commits the checkpoint together with each observation, which contains only event type, Pod UID and resource version. A reconnect resumes from the committed version and assigns a new generation so the previous reader cannot write.

The reader checks scope permission on open, at each event and when the caller polls while idle. A denied check closes the stream, including one that Kubernetes still allows to send events. The check and event processing occur separately, so revocation takes effect when the reader detects it. An expired resource version, denied permission or malformed event holds the batch. A new list can start a fresh batch. The earlier hold remains across restarts. This separate database has no proof of complete watch coverage. It holds even a batch with both scan reports if the reader never starts or coverage remains unverified.

### Rehearse completion with watch and scan evidence

The command also uses a separate disposable PostgreSQL database to rehearse completing one synthetic batch for a pinned Alpine ARM64 image. The fixture covers regular containers and uses an empty exception policy. The recovery rehearsal above supplies the control and holds batches whose watch coverage remains unverified.

In the completion rehearsal, the opening list and ordered events through a fixed marker must match a reference trace. Each container instance, including a restart or a deleted Pod, must match an independent fixture record before the rehearsal groups instances by scan target. The transaction seals the batch only after the watch evidence and both scan reports agree. Sealing retains the recorded findings. Missing or conflicting evidence holds the batch. A direct intake call returns the state stored after the coverage trigger runs. The result applies only to the fixture interval and the image under test.

### Rehearse coverage for several images

The same command adds a separate synthetic PostgreSQL trial alongside the watch recovery and single-image controls. It fixes the daily obligations at A and B and derives the runtime obligations A and C from the watch and container evidence. Each instance must match the reference before replicas can share a scan target. Each source and target pair needs its own verified scan receipt.

A successful report with a fresh database and a supported OS package analysis can establish zero raw findings for C. A missing report, a report without analysis results or unsupported OS analysis leaves a coverage gap. Evidence from a valid sibling stays private and available for review even when another target fails. A verified unlisted image adds an inventory entry and holds the batch without requesting a pull.

Expect four accepted scan receipts and two distinct findings in the sealed fixture. The shared finding from A counts once. The sealed batch sends one simulated third-party notice to each of the repository and alerts destinations. Held batches use the health category, and the unlisted case also uses the inventory category. Repeated receipt confirmation leaves those delivery counts unchanged. These results describe the synthetic fixture and its simulated destinations.

### Rehearse third-party exception expiry

The same command runs a separate synthetic PostgreSQL trial for third-party images. It preserves the verified findings privately with the advisory ID, package, installed and fixed versions, severity and publication date. This evidence lets the exception evaluator distinguish a suppressed finding from a scan with zero findings.

An exception applies through its expiry date in UTC. On the next UTC day the previous seal stays in the record. The new evaluation waits for a fresh sealed batch. The rehearsal rechecks the policy, UTC date, grant, deadline and database freshness. A policy change during evaluation discards the stale result. The synthetic clock and provider exercise exception extension, permission loss, concurrent evaluation and a lost delivery reply. Only simulated third-party notices use the resulting counts.

### Rehearse release approval and notice recovery

Run `make runtime-image-health` with Docker available. The release trial uses
a disposable PostgreSQL database and local fixtures for the tag, registry and
attestation verifier. For the design and the read-only checks of the legacy
release, see [issue #1021](https://github.com/chrysaor/jaypay-rs/issues/1021#issuecomment-8257326891).

The trial checks that the tag names the candidate commit and the approved hash
of the original release manifest. It checks the repository, index digest and
Linux child digest for the running platform. The verifier must confirm
provenance for the index and CycloneDX and SPDX attestations for that child
from the release workflow and candidate commit.

Missing or conflicting proof holds the affected target, preserves its active
findings and lets other verified targets proceed. If the registry response
ends early, expect the same hold until a complete response passes verification.
A legacy tag without an approved manifest leaves release approval unconfirmed.
Use the counts from `make runtime-image-evidence` to compare supplied records.

Expect an accepted exception to suppress the simulated claim. After UTC
expiry, require fresh scan evidence and release proof before a release claim.
Check that repeated daily and runtime findings use one claim in their
category and that recovery confirms a lost reply against the original
attempt.

## Rehearse unlisted images and private report access

Run `make runtime-image-access` with Docker available. The command uses synthetic observations, a disposable PostgreSQL 18 database and a simulated notice provider. It checks the child digest and platform against trusted fixture evidence and both complete catalogs. A verified unlisted image counts as uncovered even when both sources finish the listed scans. An independent scan gap can still raise a health signal. Conflicting evidence or scope retirement blocks any inventory send that has yet to start.

Expect `observations` to be 2 and `uncovered` to be 1. The two running containers share the same unlisted child. Expect `issues` and `alerts` to be 1 each after reconciliation of the simulated delivery.

The fixture controls login selection and uses separate PostgreSQL roles for the adapter, reviewer and publisher. The reviewer can read normalized details within a grant. Each page checks the current grant, including when revocation commits while a read waits. The publisher sees only the count and a fixed protected landing link. After restoring an earlier database copy, the fixture blocks reads and sends using the database selection kept outside the restored copy. These checks cover PostgreSQL privileges and fixture recovery. Production identity, Kubernetes report access and retention need separate validation.

## Replay evidence from an isolated ARM64 kind cluster

Use a disposable kind cluster with its own kubeconfig and a private directory for evidence. Preload the two public Alpine fixtures by the index digests pinned in `scripts/verify/runtime_kind.py` and set the workloads' pull policy to `Never`. Plan the expected workload before collection. Record its container IDs during the run with a separate setup identity, including a short Job. Collect the same workload through a scoped Pod watch. Match the container ID and Pod UID against the node before recording its runtime configuration digest and read its Pod status again. Preserve the original index, child manifest and config bytes, including whitespace, so the replay can check their digests.

Scan the listed child twice with the pinned Trivy CLI, once for each source, using the same fresh vulnerability database with updates disabled. Scan OS packages for `linux/arm64` and record the exact repository and child digest. Keep the unlisted image outside both catalogs and collect its identity evidence without scanning it.

Supply one trusted JSON object of at most 4 MiB. Use cluster and namespace identifiers for the isolated run and an evaluation time in UTC within the recorded slot.

| Fields | Evidence |
| --- | --- |
| `cluster`, `namespace`, `starts`, `deadline`, `evaluated` | Scope and slot times with timezone offsets |
| `expected_instances` | The independent list of complete container IDs |
| `instances` | For each instance, matching `before` and `after` records with `uid`, `kind`, `name`, `containerID`, `image`, `imageID` and `running`. Supply the original UTF-8 JSON as strings named `index`, `manifest` and `config`, and the runtime config digest as `observed_config`. |
| `daily`, `runtime` | Each wrapper supplies `name`, child `digest`, `platform`, zero `exit_code`, `db` and `report` as in the report comparison above. Require matching database metadata, matching sets of blocking findings and distinct scan times. |

Run the replay with Docker available. Keep the input and any raw scanner or cluster output outside Git and CI. Use only public fixtures and remove the private evidence and dedicated cluster after recording the totals.

```sh
make runtime-image-kind < "$EVIDENCE_JSON"
```

The command verifies the supplied identity and report evidence, joins the allowed scan results with the uncovered image record, and runs local PostgreSQL trials with a simulated provider. It prints integer totals and returns an error for inconsistent evidence. This replay depends on the accuracy of the supplied watch, runtime observations, independent inventory and scanner records. It does not authenticate their origin.

### Observed in the isolated run

All six rounds recorded four expected containers, including one Job per round that was absent from a later list. No image pull events were observed. Each pair of CLI scans shared nine blocking findings, counted once each, and the replay counted one uncovered image. The complete batch produced two simulated issues and two alerts across the finding and inventory categories. A held batch retained the findings, blocked their delivery and produced the same number of simulated effects across health and inventory. A separate UTC replay suppressed one finding while its exception was valid and produced one simulated alert after expiry.

Across the twelve scans, each used 203–269 ms of CPU time and peaked at 31–34 MiB of container memory. Elapsed time per scan was 2.18–3.08 s, including container startup. An empty database cache and a missing scanner executable produced distinct failure signals. Both independent scans subsequently completed with the restored cache and scanner.

In a separate 102.7 s rollout, the observer verified all 11 instances across five overlapping replacements and five restarts. After each watch timed out, a fresh list recovered the running replacement. The checks rejected ten stale observations. The rollout harness issued 229 API commands, including three denied reads. A new list alone cannot recover a deleted Job. Keep a gap open if the independent record contains an instance that the watch missed.

The admission probe denied a reproduction of the Operator's default configuration whether the pinned ConfigMap was present or absent, so the Operator trial stopped at the bootstrap gate. The admission and access probes used fixture resources. They cannot establish the permissions or cost of a running Operator. The observed scan timings and findings are from the CLI. The trial used public ARM64 fixtures and simulated receipts. JayPay release provenance, live collection, provider delivery and Dev rollout remain outside this evidence. See the [reviewed experiment plan](https://github.com/chrysaor/jaypay-rs/issues/1021).

## Compare shared and independent scans

Run `make runtime-image-plan` with Docker available. The command uses synthetic receipts and disposable PostgreSQL to rehearse concurrent claims, restart recovery and the rejection of late attempts. Expect one launch when the two sources request the same work, two launches when the scan profiles or platforms differ, and one recovered report. The fixture supplies source receipts and confirms worker termination for the retry case.

Prepare the public ARM64 Alpine child pinned in `scripts/verify/runtime_shared.py`. Save the exact 528-byte manifest, the 1,487-byte config and the compressed layer named in the manifest as three files. Retain their original bytes. The archive target checks the child, config, compressed layer and uncompressed layer before writing the Docker archive to stdout.

```sh
cat "$MANIFEST" "$CONFIG" "$COMPRESSED_LAYER" | make runtime-image-archive > "$ARCHIVE"
```

Use a dedicated local Docker volume with a fresh name matching `jp1021-[a-z0-9]{6}`. Set `LAB_VOLUME` to that name. Keep the volume exclusive to the trial and free of local scanner configuration or ignore files. Use the pinned `SCANNER` reference from `scripts/verify/runtime_shared.py` for `TRIVY_REF`. Stage a fresh Trivy vulnerability database from a trusted source under `/lab/cache` and put the archive at the exact image path on the same volume. For the public trial, the staging commands were equivalent to the following.

```sh
docker run --rm -v "$LAB_VOLUME:/lab" "$TRIVY_REF" \
  image --cache-dir /lab/cache --download-db-only
image='docker.io/library/alpine@sha256:30e6d35703c578ee703230b9dc87ada2ba958c1928615ac8a674fcbbcbb0f281'
docker run --rm --network none -i -v "$LAB_VOLUME:/lab" --entrypoint sh "$TRIVY_REF" \
  -ec 'mkdir -p /lab/docker.io/library && cat > "/lab/$1"' sh "$image" < "$ARCHIVE"
printf '%s\n' "$LAB_VOLUME" | make runtime-image-shared
```

The comparison mounts the staged volume read-only, runs the scanner with its network disabled and checks the archive and database before and after each scan. It compares two independent OS package scans with one shared scan. It also tests two scans with different package profiles even when their findings match. It prints counts and scanner resource measurements and rehearses UTC exception expiry with simulated delivery. Remove the dedicated volume and private evidence after recording the results. The trial uses generated source receipts. Live collection, registry provenance and production deduplication require separate evidence.

### Measurements on the public Alpine fixture

Five rounds each produced 49 matching findings and one simulated alert after a UTC exception expired. The independent and shared cases gave the same simulated result. A different platform also required two launches in the synthetic plan. The real scans all used ARM64.

| Case | Launches per round | Median scanner elapsed (ms) | Median CPU (ms) | Peak memory range (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Independent OS scans | 2 | 457 | 162 | 30–34 |
| Shared OS scan | 1 | 217 | 82 | 29–34 |
| OS and combined package profiles | 2 | 500 | 167 | 33–110 |

Elapsed time covers the scanner containers, including startup. CPU and elapsed time are summed within each case. Memory is the largest container peak. These numbers exclude staging, digest checks, PostgreSQL and delivery. They cannot predict end-to-end savings. The current daily jobs and the independent kind replay are unchanged.

## Rehearse Operator admission and access

Run `make runtime-image-guards` to check the local definitions for five policies and their bindings. In a fresh disposable ARM64 kind cluster running Kubernetes 1.36.4, the `policies`, `check` and `cases` modes of `scripts/verify/operator_guard.py` emit the policy list, verify installed objects and emit the request fixtures. Use the cluster's private kubeconfig and the dedicated `jp-operator-guard` namespace. Install and verify the policies and bindings before granting fixture identities access. Submit each listed request with its recorded identity and server-side dry run. Check five accepts, including replacement of the exact 14 bootstrap defaults with 24 pinned values, and 43 policy denials. Revoke fixture grants before removing the policies.

All five server dry-run rounds matched those counts. A separate authorization probe returned two allowed Pod list and watch checks and 100 denials. Live requests also confirmed two allowed observer Pod reads and nine denied report reads. The admission fixtures deny live creates and updates. The controller comparison used a separate namespace with scan Jobs blocked. The Operator reported ready with optional metrics disabled, but cache reads of SBOM and exposed-secret reports failed with those grants withheld. No workers or scan Jobs started. Keep the Operator inactive until the required cache access can be reconciled with least privilege.
