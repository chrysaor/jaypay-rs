# Rehearse a running image inventory

Use `make runtime-image-inventory` with synthetic data only. This offline comparison reads one UTF-8 JSON object of at most 4 MiB from standard input. It contacts no cluster or registry, performs no vulnerability scan and sends no notification. Never provide real Pod lists, credentials or production identifiers.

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

Counts can overlap. No observations or incomplete history also prevent complete coverage. An invalid document can invalidate the whole comparison. See [decision 0266](../decisions/0266-rehearse-running-image-matches-offline.md) and the [remaining controls](../models/runtime-images.md) before considering a live trial.
