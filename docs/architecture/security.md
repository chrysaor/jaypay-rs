# Security

Who may do what, where trust ends and what guards the supply chain. The detail is in [SECURITY](../../SECURITY.md), the Network policy and Admission policy sections of the [deployment guide](../../deploy/README.md) and [change records](../change-records.md).

## Current Architecture

```mermaid
flowchart LR
  person[Customer, staff, partner] -->|sign-in| keycloak[Keycloak]
  person -->|token| gateway[Gateway: token, role, group, rate limit]
  merchant[Server of a merchant] -->|API key| gateway
  gateway -->|its own service token| service[Service]
  service -->|service account token| other[Other service]
  service --> db[(Its own database)]
  secrets[Secrets Manager or .env] --> service
```

Current.

- **People**: Keycloak holds the credentials in three realms. The gateway checks the token on every route, the role for the admin console, and the role and group for the settlement site. A service never signs anyone in.
- **Merchants**: a server of a merchant calls with an API key, and JayPay signs the webhooks it sends.
- **Services**: on Kubernetes a service proves its name with a token of its service account, and the receiver checks the signature, the audience and whether that caller may call that route. A NetworkPolicy allows the same calls. The Compose stack checks the same proof, with tokens that a local issuer writes into a volume of each workload. [Compose identity runbook](../runbooks/compose-identity.md)
- Only a direct, verified banking-service request to money-service can ask for the grant of a batch or present what the bank did with it. The guard strips the credential and keeps the verified identities inside the request. Gateway and declared identities have no such proof.
- The database owner functions `request_payout_batch_limit` and `approve_payout_batch_limit` require distinct individual database logins for the request and its approval. The migration grants no new execute permissions.
- **Actions on money by a person**: stored with the person, the reason and the proof, and above an amount they wait for a second person.
- **Data**: the email of a member is sealed with a key from Vault in the deployment configurations. The offline AWS rehearsal verifies a separately injected key against an independent fixture from the original writer before opening the database. A database outside the cluster is reached over TLS with a checked certificate.
- **Secrets**: deployment configurations receive Secrets through environment variables and keep their values out of Git. On AWS, External Secrets Operator fills them from Secrets Manager. The opt-in membership key source reads one named immutable Secret through the Kubernetes API and verifies the approved UID and the original writer fixture before opening the database. See [0328](../decisions/0328-membership-reads-one-named-key-at-startup.md).
- **Pods**: a numeric user that is not root, no privilege escalation, an image pinned by digest and a memory limit. The API server checks the three rules. It refuses a pod that breaks one in the environments on AWS and warns on the local cluster.
- **Images**: Kyverno checks that an image of this repository carries the provenance that `release.yml` signed. It refuses a pod without it in the environments on AWS and warns on the local cluster.
- **Supply chain**: CodeQL, Trivy on files and images, gitleaks, dependency review, cargo-deny, the rules for npm packages and zizmor on the workflows. Dependabot waits 5 days for a new release. The released images are scanned again every day.

The [image comparison](../runbooks/runtime-image-inventory.md) counts incomplete and ambiguous evidence. An offline report command checks supplied Trivy results and applies the repository exception policy as of the evaluation date.

## Assessment

| Capability | State | Evidence and scope |
| --- | --- | --- |
| A service refuses a caller that cannot prove its name | Verified | `make k8s-smoke` on the local cluster sends tokens that must be refused. `make smoke` checks on Compose that a service refuses a call without a token, a gateway name without a token and the token of the gateway under another name |
| The callers the code allows are the callers the network allows | Verified | The `charts` step compares `callers.json` with the NetworkPolicy |
| The network refuses a call that is not allowed | Partial | The local cluster enforces it. EKS does not, [#202](https://github.com/chrysaor/jaypay-rs/issues/202) |
| A pod that breaks a rule is refused | Implemented | `make deploy-dev` and `make promote-prod` write the refusal into the environment repository, the local cluster warns, and the `charts` step renders both, [0165](../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md). It has not run on AWS yet |
| A secret does not reach git | Implemented | gitleaks on the commits of every pull request, and names that read like a secret get no literal |
| A known vulnerability fails a build or a daily scan | Implemented | The checks of [SECURITY](../../SECURITY.md#automated-checks). One finding in the images of others is open, [#479](https://github.com/chrysaor/jaypay-rs/issues/479) |
| An image names what built it | Implemented | `make deploy-dev` and `make promote-prod` refuse a digest without it. [0133](../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md). Its first run is the candidate of 0.19.0 |
| The cluster refuses an image without provenance | Implemented | Kyverno refuses it on AWS and warns on the local cluster, and `make k8s-admission-check` sends a pod with and without it, [0154](../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md). It has not run on AWS yet |
| Staff sign in with a second factor | Partial | Offered and not required |
| The traffic between services is encrypted | Planned | [#306](https://github.com/chrysaor/jaypay-rs/issues/306) |
| Each service has its own database role, and Kafka asks who connects | Planned | [#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| money-service signs in with a role that owns nothing, and refuses to start with more | Verified | `tests/privileges.rs` and `tests/start_checks.rs` of money-service, [0194](../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md), [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md). The other services sign in as the administrator, [#19](https://github.com/chrysaor/jaypay-rs/issues/19) |
| A running stack is scanned from the outside | Partial | The OWASP ZAP baseline scan reads what the six sites answer after the smoke on `main` and on a release branch, and fails on a finding [SECURITY](../../SECURITY.md#stack-findings) does not accept. It sends no attack, [#30](https://github.com/chrysaor/jaypay-rs/issues/30) |
| A transaction that looks wrong is held | Planned | [#241](https://github.com/chrysaor/jaypay-rs/issues/241) |
| Card data is handled | Not Implemented | No card number enters the system. [#237](https://github.com/chrysaor/jaypay-rs/issues/237) plans a top-up by card as practice of a PCI DSS environment |

## Target Architecture

- The environments on AWS enforce the NetworkPolicy, [#202](https://github.com/chrysaor/jaypay-rs/issues/202).
- Proposed, not decided: mutual TLS between the services with a service mesh, [#306](https://github.com/chrysaor/jaypay-rs/issues/306), a database role for each service and authentication at Kafka, [#19](https://github.com/chrysaor/jaypay-rs/issues/19), and a card environment under PCI DSS, [#237](https://github.com/chrysaor/jaypay-rs/issues/237).

## Architecture Evolution

| Release | Change | Record |
| --- | --- | --- |
| 0.10.0 | membership-service seals emails | [0009](../decisions/archive/0.10.0/0009-membership-service-seals-emails-with-aes-gcm.md) |
| 0.11.0 | cargo-deny checks the Rust dependencies | [0021](../decisions/archive/0.11.0/0021-cargo-deny-checks-the-rust-dependencies.md) |
| 0.13.0 | A database outside the cluster is reached over verified TLS, and GitHub Actions applies Terraform with short-lived credentials | [0037](../decisions/archive/0.13.0/0037-a-service-connects-to-a-database-outside-the-cluster-over-verified-tls.md), [0038](../decisions/archive/0.13.0/0038-github-actions-applies-terraform-with-short-lived-credentials-after-an-approval.md) |
| 0.14.0 | External Secrets Operator fills the Secrets, and who changed a member, a key or an account is recorded | [0040](../decisions/archive/0.14.0/0040-external-secrets-operator-fills-the-secrets-of-a-cluster-on-aws-from-secrets-manager.md), [0069](../decisions/archive/0.14.0/0069-who-changed-a-member-an-api-key-or-a-bank-account-is-recorded.md) |
| 0.15.0 | A service proves its name with a service account token | [0076](../decisions/archive/0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md) |
| 0.15.0 | Actions on money wait for approval by amount, and the API server checks every pod | [0077](../decisions/archive/0.15.0/0077-actions-on-money-without-the-bank-wait-for-approval-by-amount.md), [0097](../decisions/archive/0.15.0/0097-the-api-server-checks-every-pod-of-an-environment-against-three-rules.md) |
| 0.19.0 | npm runs no install script, an image carries its provenance, and ZAP scans the sites of a running stack | [0131](../decisions/archive/0.19.0/0131-npm-runs-no-install-script-and-waits-for-a-new-release.md), [0133](../decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md), [0145](../decisions/archive/0.19.0/0145-the-zap-baseline-scan-fails-on-every-finding-it-does-not-accept-with-a-reason.md) |
| 0.20.0 | Kyverno checks the provenance of an image when a pod is created, and the environments on AWS refuse a pod that breaks a rule | [0154](../decisions/archive/0.20.0/0154-kyverno-checks-the-provenance-of-the-images-of-this-repository-at-admission.md), [0165](../decisions/archive/0.20.0/0165-the-environment-repository-refuses-a-pod-that-breaks-a-pod-rule-and-this-repository-warns.md) |
| 0.21.0 | money-service signs in with a role that owns nothing, and its migrations run before it | [0194](../decisions/archive/0.21.0/0194-money-service-signs-in-with-a-role-that-owns-nothing.md), [0196](../decisions/archive/0.21.0/0196-money-service-migrates-in-a-job-before-it-starts-and-refuses-to-start-with-too-much.md) |

## Next Steps

- [#30](https://github.com/chrysaor/jaypay-rs/issues/30): a scan that attacks a running stack.
- [#202](https://github.com/chrysaor/jaypay-rs/issues/202): the network rules on AWS.
- [#479](https://github.com/chrysaor/jaypay-rs/issues/479): the open finding of the daily scan.
- [#19](https://github.com/chrysaor/jaypay-rs/issues/19) and [#306](https://github.com/chrysaor/jaypay-rs/issues/306): trust between the services.
