# Which images are running?

Proposal for [#1021](https://github.com/chrysaor/jaypay-rs/issues/1021). The [daily scans](../../.github/workflows/images.yml) start from lists. They cannot establish what ran in an environment. No collector, storage, notification or workload change is enabled here.

## Choose the smallest trial

Start with a saved synthetic inventory and the existing [image scanner](../../scripts/verify/image_scan.py). Compare it with a second inventory taken during a rollout. Measure coverage and cost before requesting cluster permissions.

| Question | [Trivy Operator](https://aquasecurity.github.io/trivy-operator/v0.25.0/settings/) | Periodic inventory and remote scan |
| --- | --- | --- |
| What runs in the cluster? | A controller, report resources and scan jobs. Bound concurrent jobs, retries, memory and CPU. | One short read per namespace, paginated as needed. Run scans on an isolated worker outside the workload cluster. |
| What access does it need? | Watch workload resources, create and observe jobs, write reports and arrange private image access. Inspect rendered roles and secret access before a trial. | Give the collector only permission to list pods in named namespaces. Keep registry credentials on the worker. No node access, secret reads or workload writes. |
| What can it miss? | A workload report still needs a join to the running container, platform and release. A deleted workload can outlive its report in an investigation. | A short job or a previous container can disappear between snapshots. A denied namespace or incomplete page breaks coverage. |
| Who evaluates exceptions? | Export complete findings to JayPay before filtering. Suppression in both places would hide findings. | Reuse the existing evaluator, release exceptions and expiry rules. |

Prefer the operator if measurements show important short-lived workloads escape snapshots and its reports cover them. In either trial pin every image by digest, review the permissions, and compare API calls, missing containers, scan lag, CPU, peak memory and registry bytes under the same churn. Neither trial authorizes an installation.

## Trace one observation

1. Bind the environment to the authenticated collector identity. Record the collection interval, expected namespaces, completed pages and a snapshot identifier. A pod list includes sensitive fields. Project it in memory, discard the raw objects and suppress response bodies in errors. Keep only a private workload reference, container kind and name, declared image, observed image ID and running interval for each observation.
2. Inspect regular, init and ephemeral [container statuses](https://kubernetes.io/docs/reference/kubernetes-api/core/pod-v1/). Include running sidecars. Keep terminated observations separate. A missing status or unresolved identity is a coverage gap. Never resolve a mutable tag today to infer yesterday's image.
3. Require a trusted repository, a platform manifest digest and a supported OS and architecture. Verify the registry descriptor and platform. A runtime ID may name a config or an index. If it cannot establish the exact child, leave it unresolved. Never fetch an arbitrary registry supplied by a pod. Flag unapproved repositories privately.
4. Search retained, verified [release manifests](../../scripts/release/release_manifest.py), including older releases. Match the repository and child digest under the correct platform. Verify membership in the index, provenance for the index and SBOM attestations for the child as [promotion](../../scripts/release/release_publication.py) does. Keep all matching versions. Compare separately with the environment's approved release. A known older image can still be unexpected.
5. Check third-party images against trusted immutable references. A tag alone is insufficient. Distinguish an unlisted digest from missing historical evidence. Neither earns an exception by name alone.
6. Scan each approved repository and child digest once per platform, scanner version and database snapshot. Share the raw result across observations, then evaluate each applicable policy separately under [SECURITY.md](../../SECURITY.md). Record the policy revision and evaluation date. Never extend an expired exception or choose the most permissive release when attribution is ambiguous.

## Bound the work and the evidence

For the trial use the [pinned Trivy image](../../Makefile) in remote mode, one scan at a time, with a proposed worker limit of two CPUs and 2 GiB. Do not mount a host container socket into the scanner. Record timeout and memory failures separately from findings. Refresh the [Trivy databases](https://trivy.dev/docs/latest/guide/configuration/db/) from approved upstream mirrors before the batch and record their identity and freshness. A failed refresh, missing database, failed pull or unreadable report leaves coverage incomplete. Keep the last successful report dated. Never present it as current.

Propose outbound authenticated delivery to a private store outside the cluster. Scope writes to one environment and use immutable snapshots. Reject replay as fresh evidence. Keep access to inventory and findings separate from public CI logs. Retain the last report after cluster deletion until the approved expiry, label it historical and test deletion. Agree on the destination, retention period, freshness limit and evidence owner before collecting real data.

## Reuse notices safely

[security_notice.py](../../scripts/verify/security_notice.py) checks open titles before creating an issue. Two writers can both see no issue. A different title per environment also bypasses the check. Do not add an independent publisher.

Combine daily and runtime evidence privately by repository, child digest, platform, advisory and package. Preserve all affected environments. Route matching observations to the existing daily category and issue. Serialize publication across sources, persist the association with the issue and reconcile an uncertain create by reading GitHub before any retry. If the outcome remains unknown, hold publication for review. Use the existing alerts and digest channels with counts and an access-controlled link only. Keep environments and finding details in the restricted report. No automatic deployment, restart or shutdown follows a finding.

## Cases to disprove the proposal

| Fixture | Required result |
| --- | --- |
| Two replicas share a child, another runs the other architecture of the same index | Two scans, three observations, each with its own platform evidence |
| An old and a new release share one child, with different exception lists | Preserve both matches and require the approved deployment identity before applying a release exception |
| A tag moves, a pod reports only a config ID, or a page is missing | No guessed digest or complete inventory claim |
| A registry outside the allowlist appears | No outbound registry call or credential forwarding |
| One scan fails while another reports a blocking finding | Preserve both the gap and the finding |
| A daily report races a runtime report and GitHub loses the create reply | One issue after recovery, or a hold while the result is unknown |
| The cluster is deleted and a previous snapshot arrives again | Historical evidence remains until expiry and cannot refresh current coverage |

## Recover a notification attempt

Run `make verify STEPS=models` to check [Delivery](image-notices/Delivery.tla) with the [six cases](image-notices/cases.json). This is an offline proposal. The publisher still checks issue titles and sends a message at each call.

Two workers represent the daily and runtime sources. They share one issue for an open category (key 0) and one alert per distinct batch (keys 1 and 2). Both sources must agree on the batch identity before competing for the same key. A new batch may alert again. The model assumes the issue remains open and the attempt record survives a restart.

Claim each key atomically before sending. A claim remains recorded even after confirmation. An owner represents every process or request still capable of delivering that attempt. Finish can stop before sending, deliver without a reply or deliver with a receipt. Only a confirmed issue unlocks alert attempts.

| Evidence after an interruption | Recovery |
| --- | --- |
| The exact issue or message is confirmed | Record the receipt without sending again. |
| Nothing was delivered and the previous attempt can no longer deliver | Release the claim for another attempt. Both facts need independent proof. |
| Only a timeout, a missing search result or an uncertain Discord reply | Retain the claim and escalate. Never infer failure or success from silence. |

TLC explored 794 distinct states under the guarded rule. No key produced two effects or a receipt without delivery. The recovery case reaches one issue and two alerts after reconciling the issue, releasing an unsent first alert and reconciling the second alert. Four deliberately weaker rules give counterexamples for stale reads, blind retries, an earlier sender still able to act and assumed success.

The model uses the true delivery count to describe what an authoritative check must establish. A worker cannot read that count directly. If proof is unavailable an unsent alert can stay on hold indefinitely. This safety check gives no delivery deadline. It does not establish durable storage across runners, a provider lookup by attempt, issue reopening semantics or recovery after loss of the attempt store. Resolve those before enabling a publisher.
