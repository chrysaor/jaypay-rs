# Security

## Reporting a vulnerability

Report vulnerabilities privately through GitHub's "Report a vulnerability" button on the Security tab. Do not open a public issue.

## Automated checks

| Check | Workflow | Runs on |
| --- | --- | --- |
| CodeQL (`javascript-typescript` for the frontend, `rust` for `backend/`, `actions` for the workflows). `.github/codeql/codeql-config.yml` leaves the Rust test code under `backend/**/tests/` out, because a test key and test values in assertion messages are no findings. | `security.yml` | Push to a long-lived branch and weekly: every language. PR: the language of what it changes, `frontend/`, `backend/` or `.github/`, and none for a PR that changes nothing of these |
| Dependency review | `security.yml` | PR |
| Trivy filesystem scan (vulnerabilities and misconfigurations, SARIF to code scanning). `.trivyignore.yaml` names the rules it leaves out, each with its file and its reason. The findings under `frontend/` are uploaded as the category `trivy-frontend` and all others as `trivy-backend`. | `security.yml` | Push to a long-lived branch and weekly. PR that changes `backend/`, `frontend/`, `infra/`, `deploy/`, `.trivyignore.yaml` or the scan |
| gitleaks secret scan | `security.yml` | PR (PR commits only), push to a long-lived branch (pushed commits only), weekly (full history) |
| Trivy image scan of every image this repository builds, `make scan-images`, which fails as [Image findings](#image-findings) says. | `release.yml` | Push to `release/**` |
| Trivy image scan of every image that Compose and the charts run and this repository does not build, `make scan-third-party-images`, which fails as [Image findings](#image-findings) says. A pull request scans only the images it adds or changes. | `images.yml` | Daily, by hand, and a PR that changes `compose.yaml`, a Dockerfile under `infra/docker`, `deploy/`, `image-exceptions.json` or the scan |
| OWASP ZAP baseline scan of the six sites of the running stack after `make smoke`, `make zap`, which fails as [Stack findings](#stack-findings) says. The reports are the artifact `zap-reports` of the run. | `.github/actions/smoke`, used by `smoke.yml` and the amd64 job of `release.yml` | Push to `main` and to `release/**` |
| Trivy image scan of the images of the newest release, read from the registry by the newest tag `v*`, `make scan-release-images`, with the same rules and the exceptions of the image as it is built. A vulnerability that is published after a release is found here. | `images.yml` | Daily and by hand |
| The digest of the open alerts of code scanning and Dependabot, `scripts/verify/security_notice.py`, see [Notices](#notices) | `security-digest.yml` | Daily and by hand |
| Dependabot version updates (cargo, npm, github-actions, docker, docker-compose, terraform) | `dependabot.yml` | Weekly, grouped, PRs into `main`. A version update waits until the release is 5 days old, a security update does not wait |
| Dependabot auto-merge | `dependabot-auto-merge.yml` | On every Dependabot PR. Patch and minor updates merge into `main` once every other check of the PR passed, and stay open when one fails. Major updates wait for a person |
| cargo-deny on `backend/Cargo.lock`: RustSec advisories, yanked and unmaintained crates, the licences `backend/deny.toml` allows, crates.io as the only source | `ci.yml`, the `dependencies` step of `make verify` | PR and push to a long-lived branch |
| The npm packages of `frontend/package-lock.json`, development packages included: `npm audit` for the advisories npm knows, and `scripts/verify/npm_packages.py`, which fails for a package with an install script that `frontend/npm-packages.json` does not list with a reason, for a licence that file does not allow, for a package that names none, for one that does not come from the npm registry, and when `frontend/.npmrc` no longer turns install scripts off or sets no wait | `security.yml`, the `npm` step of `make verify` | Push to a long-lived branch and weekly. PR that changes `frontend/` or the check |
| zizmor on `.github/workflows` and `.github/actions`, beside actionlint: what a workflow may be made to do, such as a credential a checkout leaves behind, an expression of a pull request inside a script, or a cache a release reads. `.github/zizmor.yml` turns off the rule `self-repository`, because actionlint 1.7.12 refuses the syntax it asks for. | `ci.yml`, the `actionlint` step of `make verify` | PR and push to a long-lived branch |
| `make verify` steps: changelog, docs, English-only and env checks, terraform, actionlint, Helm charts, dependencies, backend, frontend | `ci.yml` | PR and push to a long-lived branch; backend and frontend only when they change |

In this table, a long-lived branch is `main` or `release/**`.

In `security.yml` a job that has nothing to check is skipped, never the workflow, and the job `security` runs always and fails when a job before it failed or was cancelled. It is the one check of this workflow a branch has to require, see decision [0130](docs/decisions/archive/0.19.0/0130-the-security-jobs-run-by-what-changed-behind-one-gate.md). `scripts/verify/security_workflow.py`, in the `actionlint` step of `make verify`, fails when the gate does not need a job, when a push or the weekly run would not check everything, and when the path filter of `changes` would run a job of the backend for a pull request that changes only `frontend/`, a job of the frontend for one that changes only `backend/`, any job but the analysis of the workflows for one that changes only `.github/workflows/`, or any of them for one that changes only a document. Dependabot labels its pull requests of cargo `backend` and those of npm `frontend`.

`frontend/.npmrc` sets `ignore-scripts=true`, so `npm ci` and `npm install` run no install script of a package, on a machine, in CI and in the image build, and `min-release-age=5`, so npm resolves no release that is younger than 5 days when it writes the lock file. The wait does not apply to `npm ci`, which installs what the lock file names. A package that needs its script to work is listed in `frontend/npm-packages.json` with the reason, and its script is then run by name where it is needed.

The weekly run is Monday 03:00 KST. The daily image scan runs at 06:00 KST and the digest at 07:30 KST. GitHub runs a schedule from the default branch, `main`. The daily scan therefore also takes the list of third-party images of the newest release tag, and its summary names those that `main` no longer runs. Those are judged with `image-exceptions.json` of that release, because an image that `main` already updated needs no exception there any more, and an exception of the release that nothing needs does not fail the scan.

## Review of a change

The checks above find known patterns. A person or an agent that reviews a change asks the questions below, for the parts the change touches. The sections further down name what is not covered yet, so a finding is a change that opens a new gap or widens a known one. Environment variables and secrets are in [AGENTS.md](AGENTS.md#code-review-rules), money and concurrency in [backend/AGENTS.md](backend/AGENTS.md#code-review-rules), the cluster in [deploy/AGENTS.md](deploy/AGENTS.md#code-review-rules) and AWS in [infra/terraform/AGENTS.md](infra/terraform/AGENTS.md#code-review-rules).

| Part | Ask |
| --- | --- |
| Who calls | Does every new route check a customer token, a staff token, an API key or a service identity, and is it refused when the proof is missing? Is a new caller of another service in `callers.json`, for that route only? |
| What the caller may do | Does the code check that the member, payment, refund or merchant belongs to the caller, and not only that the caller is signed in? Does a staff route name the role or group it needs? |
| Identity from the request | Is a member, a merchant, a staff member, a price or a fee taken from a body or a header where the server could know it itself? |
| Actions of staff | Is an action on money stored with the person, the reason and the evidence in the transaction of the action, and does it wait for a second person above the limit? |
| Input | Is every field limited in length, range and form before it is used? Is a list limited in length, and a page in size? |
| Queries | Are values bound and never formatted into SQL? Where `AssertSqlSafe` is used, does only a constant of the code reach the text, never input? |
| Calls to an address a user chose | Does the call refuse private, loopback and link-local addresses after the name is resolved, follow no redirect and end after a time limit? The webhooks of merchants do this. |
| Keys, tokens and signatures | Does the value come from a cryptographic random source, is it stored as a digest or sealed, shown once and compared in constant time? Does a token have an end, and can it be revoked? |
| Personal data | Does a log, a trace, an event, an export or an error hold an email, an address, an account number or a token? Does an answer hold a field its reader does not need? |
| Errors | Does an answer to a caller leave out SQL, addresses of services, file paths and whether another account exists? |
| Limits | Can one caller make the service work without a bound, by many requests, a large body, a slow query or an attempt that never counts? |
| The sites | Is HTML from outside never set as markup, and is a link or a redirect limited to known addresses? Does the `Content-Security-Policy` stay as narrow as before? |
| Dependencies and workflows | Is a new package needed, maintained and from its usual registry? Does a workflow keep the smallest `permissions`, pin each action by commit and run no text of a pull request as a script? |
| A check that is turned off | Does a new exception name one finding, its reason and its end? |

A report of a finding says who the attacker is, what they send and what they gain. A finding that can be used on a released version goes through [Reporting a vulnerability](#reporting-a-vulnerability) and not into a public comment.

## Notices

Two Discord channels receive what the checks find, each through a webhook that is a secret of the repository. Without the secret nothing is sent and the rest of the run goes on. The repository is public, so a message holds counts, names of images and jobs, and links, never a value that was found and never the detail of a finding that is not fixed.

| What | Where | Acted on within | Action |
| --- | --- | --- | --- |
| A secret that was found | Alerts channel, when `SECURITY_SECRET_ALERTS_TOKEN` is set. The mail of GitHub in any case | The same day | Revoke the value and issue a new one first, then clean the history. Never the other way round |
| A new CRITICAL alert with a fix | Alerts channel, and an issue with the label `security` | 7 days | A PR that raises the version. A hotfix when a release that has it is out |
| A failed scheduled scan, of the third-party images, of the images of the newest release or of the weekly `security.yml`, and a failed image scan of a release | Alerts channel, and an issue with the label `security` | 7 days | Fix what blocks, as [Image findings](#image-findings) says |
| A HIGH alert with a fix | Digest channel | 30 days | In the next release |
| A CRITICAL or HIGH alert without a fix | Digest channel | 30 days, 90 days | Write in an issue whether its path can be reached, and an exception with an end |
| Alerts below HIGH | Digest channel, their number on a Monday | None | Left to the weekly updates of Dependabot |
| A daily scan that has not run on its schedule for 3 days, the weekly one for 10 | Digest channel, each day while it lasts | 7 days | Find why the schedule stopped |

- The alerts channel is `SECURITY_ALERTS_WEBHOOK_URL`, the digest channel `SECURITY_DIGEST_WEBHOOK_URL`.
- The digest opens with the number of open CRITICAL and HIGH alerts and the number past their limit. It names what is new since the last digest that succeeded, what came within 2 days of a limit of 7 days or within 7 days of a longer one, and what passed its limit, again every 7 days after that. A day on which none of these changed sends nothing.
- An issue is opened once: a run that finds an open issue with the same title opens none. The closed issue is the record of what was done.
- A message is sent once a day at the latest, by the digest, not at the moment an alert appears. GitHub mails the owner at that moment.
- The token of a workflow cannot read the alerts of secret scanning. They are counted only when the owner stores a token that may read them as `SECURITY_SECRET_ALERTS_TOKEN`.
- An alert of CodeQL is closed by a person, with the reason: fixed, not reachable with the evidence, or a false positive.

## Release job permissions

Release build and scan jobs have read-only repository access. A separate job reports scan failures using allowlisted image names and counts. Platform publishing jobs verify the archive and the IDs and platform of the loaded images before signing in to the registry. See the [release procedure](CONTRIBUTING.md#release-and-hotfix-step-by-step).

## Provenance of an image

From the release after 0.18.0, each image of a release candidate carries an attestation, signed through Sigstore with the identity of the workflow, that says `release.yml` of this repository built that digest from which commit. A tag `vX.Y.Z` gives its name to a candidate only after every image of the candidate has one, so a release without provenance is not published. The attestation is stored at GitHub and next to the image in the registry, as a tag `sha256-<digest>`.

Read the approved release manifest before checking an image. Match its name, image index digest, version and full source commit to the proposed deployment. For a candidate, use the manifest from its release run. For a published release, use the immutable release asset. Set `version` without the leading `v`, `commit` to the full commit and `index` to the digest including `sha256:`. For example, to check the money service, run

```sh
image=ghcr.io/chrysaor/jaypay-rs-money-service
gh attestation verify "oci://$image@$index" --repo chrysaor/jaypay-rs \
  --signer-workflow chrysaor/jaypay-rs/.github/workflows/release.yml \
  --source-ref "refs/heads/release/$version" --source-digest "$commit" \
  --predicate-type https://slsa.dev/provenance/v1 || exit 1
```

Keep the image index digest in the workload reference. A platform digest can have both SBOMs and still fail the provenance check because the workflow signs provenance for the index.

Each platform has two signed software bills of materials (SBOMs). Trivy writes both lists. Services built with `cargo auditable build` include crate information in the binary. Compare the registry index with the manifest and set `platform` to the matching platform digest including `sha256:`. Repeat the checks for both `linux/amd64` and `linux/arm64`.

```sh
docker manifest inspect "$image@$index" || exit 1
for predicate in https://cyclonedx.org/bom https://spdx.dev/Document/v2.3
do
  gh attestation verify "oci://$image@$platform" --repo chrysaor/jaypay-rs \
    --signer-workflow chrysaor/jaypay-rs/.github/workflows/release.yml \
    --source-ref "refs/heads/release/$version" --source-digest "$commit" \
    --predicate-type "$predicate" || exit 1
done
```

`make sboms IMAGE=<repository>@<digest> NAME=<file name>` writes both lists of an image to `build/sbom`.

`make deploy-dev` and `make promote-prod` verify the release workflow, branch and commit for the service and frontend image digests they write. A failed provenance check stops the write. See decision [0133](docs/decisions/archive/0.19.0/0133-an-image-carries-its-provenance-and-two-sboms-and-a-tag-checks-the-provenance.md).

At Pod admission, [Kyverno](deploy/README.md#image-provenance) checks the signature of JayPay image provenance against the release workflow on a release branch. External workload namespaces use `deny`. Platform and local namespaces use `warn`. Unlabelled namespaces skip this check. Admission alone cannot establish that the image came from the intended release commit or that both platform SBOMs are present.

## Image findings

If an image scan fails, check scanner availability and database access, then repeat the scan for the same image. The batch keeps the other results and fails even if every readable report is clear. A valid Trivy image report can omit an empty results list. An empty object or unreadable response is a scan failure. Raw process errors are withheld from the log.

The [runtime inventory rehearsal](docs/runbooks/runtime-image-inventory.md) accepts synthetic Dev evidence only. Never send raw Pod lists, tokens or real workload identifiers. It counts candidate scan targets. The offline report command checks supplied Trivy output and uses the repository exception policy on the evaluation date. This comparison relies on supplied evidence for the scan's provenance.

`scripts/verify/image_scan.py` runs Trivy on each image and decides. The images this repository builds come from the local Docker. The third-party images come straight from their registries, as `linux/amd64` unless `THIRD_PARTY_PLATFORM` names another platform, so the scan pulls none of them into Docker and gives the same result on every machine. `make third-party-images` lists them: every image that `infra/docker/compose.yaml` runs and does not build as `jaypay/<name>`, the image of the last `FROM` of a Compose build that is not one of ours, such as the Collector, and every image in the rendered charts and installs of `build/charts` that is not `ghcr.io/chrysaor/jaypay-rs-*` or `localhost/jaypay-rs-*`. Nobody writes the list by hand.

- A CRITICAL or HIGH finding with a fixed version fails the scan, unless `image-exceptions.json` accepts it. Such a finding means a newer package exists that the image does not ship yet.
- A CRITICAL or HIGH finding without a fixed version does not fail the scan. Nobody can fix it by updating, so failing on it would only teach people to add exceptions. The output lists each one with the day it was published, and the summary of the workflow run lists all of them. Once a fix is published, the same finding fails the scan like any other.
- A finding without a fix that waits more than 30 days if CRITICAL or 90 days if HIGH is marked as past its limit in the output and the summary, and the workflow shows it as a warning. It still does not fail the scan: the owner decides whether to replace the image or accept it.
- MEDIUM, LOW and UNKNOWN findings are counted in the output and do not fail it.
- An exception names an image as a repository without tag or digest, a severity, the reason, the issue that tracks it, the day it expires, and the findings it accepts, each as a finding id and a package. It holds for that image, those packages and every tag of the image, so an update that still has the finding keeps it.
- An exception for CRITICAL findings lasts at most 30 days, for HIGH findings at most 90 days, so the riskier ones come back first. It accepts a finding of its severity or lower, so a finding that is rescored from HIGH to CRITICAL fails again.
- An expired exception no longer accepts its findings, which fails the scan again. An exception that lists a finding the scan of its image no longer reports with a fixed version, because the image is fixed or the finding has no fix, fails the scan too, so the exception is removed once nobody needs it.
- The `scripts` step of `make verify` checks the file: every field, a link to an issue, a severity, a date within its limit, no finding twice.

Fix a finding by moving to an image that has the fix, the next release of the upstream image or, for an image of ours, a base image or a package update in its Dockerfile. Write an exception only when no such image exists, and say in its reason why the finding stays.

## Stack findings

`make zap` runs the baseline scan of OWASP ZAP, `ZAP_IMAGE` of the `Makefile` pinned by digest, on each site of `zap-baseline.json`: the six ports of the gateway, 8090, 8091, 8094, 8097, 8098 and 8099. ZAP spiders each site for a minute and reads what it answers, its headers, cookies and pages, and sends no attack. `scripts/stack/zap_baseline.py` reads the JSON report of each site and decides.

- A finding of any risk, Informational included, fails the scan, unless `zap-baseline.json` accepts its rule for that site.
- An accepted rule names the ZAP rule number, its name, the highest risk it accepts, the sites and the reason. A finding of the same rule at a higher risk fails, and so does the rule on a site the entry does not name.
- An accepted rule that the scan of a site no longer reports is printed as a warning, so the entry is narrowed or removed.
- ZAP that stops with an error or writes no report fails the scan.
- The unit tests of `scripts/stack` check the file: every field, a known risk, the sites of the file, a reason, no rule twice.

`build/zap` holds the HTML, JSON and Markdown report of each site and `summary.md`, and the workflow adds the summary to the run. Fix a finding in the gateway, whose route of each site sets the headers of [deploy/README.md](deploy/README.md), or in the site. Accept it only when the finding names no weakness of JayPay, and say in its reason what the scan matched. Decision [0145](docs/decisions/archive/0.19.0/0145-the-zap-baseline-scan-fails-on-every-finding-it-does-not-accept-with-a-reason.md).

The scan reads only what a spider finds without running scripts and without signing in, so the screens behind a sign-in and the API routes are not in it. An active scan and a penetration test are [#30](https://github.com/chrysaor/jaypay-rs/issues/30).

## Admin console access

The admin console requires a staff account in the Keycloak realm `staff`. Keycloak stores the passwords, signs staff in with the Authorization Code flow and PKCE, and locks an account for a minute after 5 wrong passwords in a row, longer with each further failure up to 15 minutes. The gateway checks the Keycloak token's signature, issuer, audience and expiry, and the role of the route, before it forwards an `/api` request. The roles viewer, operator and admin, the decision table and the password policy are described in [infra/docker/README.md](infra/docker/README.md#staff-accounts) and [docs/system-reference.md](https://github.com/chrysaor/JayPay/blob/v0.9.0/docs/architecture.md#admin-console-sign-in-through-keycloak).

The realm file `infra/docker/keycloak/import/staff.json` holds no password or secret. The first three accounts and their passwords come from `STAFF_*` keys in `infra/docker/.env`, and the Keycloak `admin` password from `KEYCLOAK_ADMIN_PASSWORD`. `scripts/stack/init-env.py` generates them and git ignores the file. The repository holds no default username or password. The Keycloak admin console listens on `127.0.0.1:8092` only and is not proxied by the admin site.

What the gate does not cover:

- The service ports `127.0.0.1:8081` to `8087` and `8093` reach the services without a staff token. They serve neither health nor metrics. Those answer only on the management port 9080, as `/health` and `/metrics`. No host port publishes it, but in Compose every container on the network reaches it. In the cluster a NetworkPolicy admits only Prometheus, and the kubelet probes it.
- The gateway forwards for the customer site on 8090 only the requests its screens make, listed in `customerSite.routes` of `deploy/charts/gateway/values.yaml`, and every other `/api/` path answers 404. It forwards those without a login, and a member id is all that sign-in asks for.
- An authenticator app is optional for staff accounts. Requiring it is one line in the realm, the `CONFIGURE_TOTP` required action, which `make smoke` would then have to answer.
- An access token stays valid for 2 minutes, plus the clock skew the gateway allows. Disabling an account stops its sign-in and refresh at once, but its access token keeps working for up to 3 minutes. Signing out ends the Keycloak session.
- The local stacks serve Keycloak over plain HTTP, and the brute force lockout counts failures per account, not per address.

## Local stacks

Both local stacks run every container as a numeric non-root user with every capability dropped, no privilege escalation and, except Keycloak, a read-only root file system. The one exception is the OpenTelemetry Collector in Compose, which runs as root with no capability, a read-only root file system and one read-only mount of `/var/lib/docker/containers`, because only root can list the Docker log files it reads. Compose sets `no-new-privileges` and the cluster sets `seccompProfile: RuntimeDefault`. Every host port binds to `127.0.0.1`. `make verify` fails when Compose or the cluster loses one of these settings or when they differ, and `make smoke` and `make k8s-smoke` fail when another container runs as root or a port is reachable beyond the loopback address. [infra/docker/README.md](infra/docker/README.md#container-privileges) lists what each container may write.

The API server of a cluster checks every pod of the namespaces `local`, `dev`, `prod` and `platform` for an image pinned by digest, a non-root user without privilege escalation and a memory limit, with ValidatingAdmissionPolicies. It writes the audit annotation, and warns on the local cluster, which runs the values of this repository. In `dev` and `prod` of the environment repository, which run on AWS, it refuses the pod, because `make deploy-dev` and `make promote-prod` write `validationActions: [Deny, Audit]` there. See [deploy/README.md](deploy/README.md#admission-policy).

- membership-service reads its encryption key from Vault at startup with `VAULT_MEMBERSHIP_TOKEN`, which may read that key and nothing else. It fails to start when Vault does not answer, refuses the token or holds no key, so it never encrypts with another key.
- Anonymous Grafana visitors are viewers, and only `admin` with `GRAFANA_ADMIN_PASSWORD` may change dashboards, datasources or users. Grafana reads ClickHouse as `grafana`, which may only read the `otel` database. The copies of payments, payouts and the ledger for the reports of the settlement site are in a second ClickHouse, `settlement-clickhouse`, which has no user for Grafana and publishes no port: its one user is read-only and reads the copies only, and it reads PostgreSQL as roles that may only `SELECT` the columns of the reports. Kafka UI is read-only.

What this does not cover:

- Vault runs in dev mode: unsealed, in memory, over plain HTTP, with the root token in `infra/docker/.env`. A production Vault needs storage, unsealing, TLS and an auth method per service instead of a fixed token.
- A viewer in Grafana can still run any `SELECT` on `otel` and any PromQL query through Explore, so anyone on the machine reads every log and trace.
- Kafka takes any client on its loopback port, and inside the Compose network every container reaches it ([#100](https://github.com/chrysaor/JayPay/issues/100)).
- Keycloak keeps a writable root file system.

## Payments and settlement

A payment takes its price from the paying member's wallet once, through money-service with a request id derived from the payment, and the server sets the fee. The merchant must be a valid corporate member, and the price is a whole number from 1 to 10000000. A paid payment moves to settled once, and its payout goes to the bank under one request id, so it is paid out at most once. [docs/flow-states.md](docs/flow-states.md#payment) and [docs/api-contract.md](docs/api-contract.md#payment-service) have the rules and the rounding.

What this does not cover:

- The paying member comes from the request body, so anyone who reaches the customer site can pay from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- payment-service trusts any caller of money-service and membership-service, and they trust it, with no service-to-service authentication ([#100](https://github.com/chrysaor/JayPay/issues/100)).
- A payout that the bank refuses or does not answer is logged, not retried.

## Remittances

A remittance takes the amount from the sender's wallet once and either gives it to the receiving member once, sends one bank transfer, or gives it back to the sender. Each move goes through money-service with a request id derived from the remittance, and the client's `requestId` makes a repeated request answer with the first result. The amount is a whole number from 1 to `REMITTANCE_AMOUNT_MAX`, and the receiver must be a valid member other than the sender or an account the bank accepts. [docs/flow-states.md](docs/flow-states.md#remittance) has the statuses and what finishes on its own.

What this does not cover:

- The sender comes from the request body, so anyone who reaches the customer site can send money from any member's wallet ([#91](https://github.com/chrysaor/JayPay/issues/91)).
- remittance-service trusts any caller of money-service, membership-service and banking-service, and they trust it, with no service-to-service authentication ([#100](https://github.com/chrysaor/JayPay/issues/100)).
- banking-service sends a bank transfer once per request id, and a repeated request asks the bank again under the same id. That is safe only while the bank deduplicates by that id. The fake bank keeps its memory in the process. A transfer the bank does not answer waits until the same request is sent again.
- No staff role may settle a payment by hand. payment-service settles a payment only after the bank confirmed its payout.
- The saga, the events and the bank transfer leave account numbers out of their log text.

## Service identity

On Kubernetes a service proves its name to the service it calls with a token of its Kubernetes service account, decision [0076](docs/decisions/archive/0.15.0/0076-a-service-proves-its-name-with-a-kubernetes-service-account-token.md). `SERVICE_IDENTITY` chooses the way: `deploy/envs/*/service.yaml` and `infra/docker/compose.yaml` set `proven`, and a service does not start without `proven` or `declared`. shop-server, which stands for a company outside JayPay and takes no call from a service, is the one workload on `declared`. On Compose the container `compose-identity` stands in for the API server: it writes the tokens into a volume of each workload and answers the keys, see the [runbook](docs/runbooks/compose-identity.md) and decision [0321](docs/decisions/archive/0.23.0/0321-the-default-compose-stack-proves-service-identity.md).

- The service chart mounts at `/var/run/jaypay/service-tokens/<service>` a token for each service named by a `SERVICE_*_URL` of the workload, with that service as the audience and a life of 10 minutes, which the kubelet renews. The HTTP client of `jaypay_common` reads the file of the host it calls before every request and sends it in `X-JayPay-Service-Token`. The gateway mounts a token for each service it routes to, and a Lua `EnvoyExtensionPolicy` removes the header a client sends and puts the token of the service in the path `/api/<service>/`.
- On `proven` the receiver checks the signature with the keys the API server publishes, which it reads with its own token from `/var/run/jaypay/identity`, keeps for 5 minutes and reads again, at most every 10 seconds, for a key it does not know. It checks the issuer, that the audience is itself and that the token has not expired. The caller is the service account of the token, a service of the same namespace or the proxies of the gateway, whose account starts with `gatewayAccount` of the service chart.
- Refusals: 401 `SERVICE_TOKEN_MISSING` without a token, 401 `SERVICE_TOKEN_INVALID` for a wrong signature, issuer or audience or an expired token, 503 `SERVICE_KEYS_NOT_READ` when the keys cannot be read, 403 `SERVICE_NAME_MISMATCH` when `X-JayPay-Service` names another service than the token, 403 `CALLER_NOT_ALLOWED` for another account or a route the caller may not call, 403 `STAFF_HEADER_NOT_FROM_GATEWAY` for `X-JayPay-Staff`, `X-JayPay-Staff-Roles` or `X-JayPay-Staff-Groups` from a caller other than the gateway, and 403 `SITE_HEADER_NOT_FROM_GATEWAY` for `X-JayPay-Customer-Site` or `X-JayPay-Member-Id` from one. Each counts in `service_identity_refusals_total` with its reason as `reason`.
- `backend/libs/common/callers.json` lists for each service the routes other services call and which services may call each. The gateway may call every route. The `charts` step of `make verify` fails when the callers it lists for a service differ from the services the NetworkPolicy lets reach its `http` port.
- A request that passes carries the proven name in `X-JayPay-Service` and `X-JayPay-Service-Proof: PROVEN`, which both modes remove from what a caller sends. A change record keeps it in `service_proof`, see [docs/change-records.md](docs/change-records.md).
- `make k8s-smoke` sends its direct calls to banking-service and money-service with a token of the gateway's account that `kubectl create token` makes, and checks that banking-service refuses a token of payment-service that names remittance-service, a call without a token, a token of money-query-service on a route it may not call, and a token of payment-service that names a staff member.

## Known findings

None. When a secret reaches git history, rotate it first, then add its single gitleaks fingerprint to `.github/.gitleaksignore` and pass that file to gitleaks with `--gitleaks-ignore-path`, so the rule keeps catching every other match.

## Running the checks locally

From the repository root, `make scan` runs both of these:

```sh
docker run --rm -v "$PWD:/repo" -w /repo aquasec/trivy:0.76.2 fs --scanners vuln,misconfig --ignorefile .trivyignore.yaml .
docker run --rm -v "$PWD:/repo" ghcr.io/gitleaks/gitleaks:v8.30.1 git /repo --redact --verbose
```

The gitleaks command scans full history, like the weekly run. Add `--log-opts=origin/main..HEAD` to scan only your branch, like a PR run.

`make up smoke zap` starts the stack and runs the ZAP baseline scan as `smoke.yml` does, and `make zap ZAP_SITES="web admin"` scans only the sites named.

`make images scan-images` builds every image of this repository and runs the same image scan as `release.yml`. `make scan-release-images` scans the images of the newest release from the registry. `make scan-third-party-images` scans the third-party images as `images.yml` does on its schedule, and `make scan-third-party-images THIRD_PARTY_IMAGES="<image> ..."` only the images named.
