SERVICES := $(shell python3 scripts/verify/service_images.py built)
FRONTEND_APPS := web admin partner settlement shop developers
IMAGES ?= $(strip $(SERVICES) $(addprefix frontend-,$(FRONTEND_APPS)) grafana gateway)
THIRD_PARTY_IMAGES ?=
THIRD_PARTY_PLATFORM ?= linux/amd64
RELEASE ?= $(shell git tag --list 'v*' --sort=-v:refname | head -1)
SCAN_RESULT ?=
REGISTRY ?= ghcr.io/chrysaor
TAG ?=
GITHUB_REPOSITORY ?= chrysaor/jaypay-rs
ENV_REPO_DIR ?=
CHART_REVISION ?=
VERSION ?=
STEPS ?=
TRAFFIC_ARGS ?=
LOAD_ARGS ?=

TRIVY_IMAGE := aquasec/trivy:0.76.2@sha256:8f6bb947dbc528902e11f2f5be52f7b519f6a39d5d148f41166f2040499768fb
GITLEAKS_IMAGE := ghcr.io/gitleaks/gitleaks:v8.30.1@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f
ZAP_IMAGE := ghcr.io/zaproxy/zaproxy:2.17.1@sha256:d0fa70b1d435b883ed66ab97f8b50a5406dc75e9fbaeef80a8884293c8f9437c
ZAP_REPORTS ?= build/zap
ZAP_SITES ?=
TRIVY_CACHE_VOLUME := jaypay-trivy-cache
TRIVY_CACHE := -v $(TRIVY_CACHE_VOLUME):/root/.cache/trivy
IMAGE_SCAN := python3 scripts/verify/image_scan.py scan --trivy $(TRIVY_IMAGE) --cache $(TRIVY_CACHE_VOLUME) --exceptions image-exceptions.json $(if $(SCAN_RESULT),--result $(SCAN_RESULT))
FRONTEND_DEPS := frontend/node_modules/.package-lock.json
GIT_COMMON_DIR :=$(shell git rev-parse --path-format=absolute --git-common-dir)

.DEFAULT_GOAL := help
.PHONY: runtime-image-inventory runtime-image-notices rollout-dev-observe rollout-dev-rollback rollout-dev rollout-dev-stage rollout-dev-stage-pods help events build test coverage verify verify-selftest image images scan scan-images third-party-images scan-third-party-images scan-release-images image-fingerprint save-images load-images scan-notice push push-manifest subjects sboms push-charts release-manifest approved-manifest promote publish-release deploy-dev promote-prod up up-prebuilt seed smoke zap e2e down k8s-up k8s-smoke k8s-argocd-ui k8s-oidc-check k8s-gitops-check k8s-policy-check k8s-down network-policy dependency-images gateway-config diagrams terraform-docs lock release-branch cluster-up cluster-down traffic load shop-key k8s-admission-check

help:
	@echo "make build                     compile the backend and build the frontend"
	@echo "make build SERVICE=<name>      compile one service of the backend"
	@echo "make test SERVICE=<name>       run the tests of one service"
	@echo "make image SERVICE=<name>      build the image of one service, and compile only that service and what it uses"
	@echo "make test                      run backend and frontend tests"
	@echo "make coverage                  run the frontend tests and print their line coverage"
	@echo "make verify [STEPS=...]        the gate: $$(sed -n 's/^ALL_STEPS=(\(.*\))/\1/p' scripts/verify/verify.sh)"
	@echo "make knowledge                 check the offline wallet review search baseline"
	@echo "make knowledge-manual          find a phrase in one local manual chapter"
	@echo "make knowledge-search          read synthetic wallet questions from standard input"
	@echo "make payment-budget            report 28 days of payment SLO counts from JSON on stdin"
	@echo "make rollout-dev               rehearse a Dev rollout with JSON on stdin"
	@echo "make rollout-dev-stage         check Dev evidence against a rollout stage on stdin"
	@echo "make rollout-dev-observe       replay a simulated Dev observation on stdin"
	@echo "make rollout-dev-rollback      check a simulated return window and drain in Dev"
	@echo "make rollout-dev-stage-pods    check Dev stage evidence and Pod coverage on stdin"
	@echo "make verify-selftest           prove the gate fails on planted errors"
	@echo "make images                    build jaypay/<service> of every service in Rust, jaypay/frontend-<app>, jaypay/grafana and jaypay/gateway"
	@echo "make scan                      trivy fs scan and gitleaks history scan"
	@echo "make scan-images [IMAGES=...]  trivy scan of the images make images built, fails on a fixable HIGH or CRITICAL finding without an exception in image-exceptions.json"
	@echo "make third-party-images        list the images that Compose and the charts run and this repository does not build"
	@echo "make runtime-image-evidence    compare synthetic Dev provenance and SBOM checks on stdin"
	@echo "make runtime-image-reports     compare offline Trivy reports for synthetic Dev observations"
	@echo "make runtime-image-plan        rehearse shared claims and recovery in disposable PostgreSQL"
	@echo "make runtime-image-archive     build the fixed Alpine archive from verified fixture bytes"
	@echo "make runtime-image-shared      compare offline scans with the staged volume name on stdin"
	@echo "make runtime-image-guards      check the dry-run Operator admission fixtures"
	@echo "make runtime-image-kind        replay private evidence from the isolated ARM64 kind trial on stdin"
	@echo "make runtime-image-access      rehearse unlisted images and restricted report reads"
	@echo "make runtime-image-health      rehearse alerts for missing or incomplete image scans"
	@echo "make runtime-image-intake      join synthetic daily and runtime reports before a notice"
	@echo "make runtime-image-recovery    rehearse durable image notices in disposable PostgreSQL"
	@echo "make runtime-image-delivery    rehearse one issue and one alert for repeated image findings"
	@echo "make runtime-image-notices     compare synthetic daily and Dev findings on stdin"
	@echo "make runtime-image-operator    check the inactive Trivy Operator chart and report installation blockers"
	@echo "make runtime-image-rollout     measure two synthetic Dev inventories during a rollout"
	@echo "make runtime-image-inventory   compare synthetic Dev image evidence on stdin"
	@echo "make scan-third-party-images [THIRD_PARTY_IMAGES=...]  trivy scan of those images from their registries, fails like scan-images"
	@echo "make scan-release-images [RELEASE=<vX.Y.Z>]  trivy scan of the images of a release in $(REGISTRY), the newest tag v* without RELEASE, fails like scan-images"
	@echo "make push TAG=<tag>            push images to $(REGISTRY)/jaypay-rs-<name>:<tag>"
	@echo "make push-manifest TAG=<tag>   join <tag>-amd64 and <tag>-arm64 into the image list <tag>"
	@echo "make subjects TAG=<tag>        print the images of <tag> with their digests and those of their platforms, as the provenance job reads them"
	@echo "make sboms IMAGE=<repository>@<digest> NAME=<file name>  write the CycloneDX and the SPDX list of what that image holds to build/sbom"
	@echo "make verify-dev-readiness PARITY_REPO=<local clone>  check Dev identities, alert routing and settlement TLS offline"
	@echo "make verify-gitops-parity PARITY_REPO=<local clone>  compare inactive Dev and platform rules"
	@echo "make verify-oci            compare local service packages and test Argo CD with pinned sources"
	@echo "make push-charts TAG=<version> publish each chart of deploy/charts but gitops as <version> under $(REGISTRY)/jaypay-rs-charts"
	@echo "make release-manifest VERSION=<X.Y.Z> RUN=<id> ATTEMPT=<n>  write the digests of the images and charts of the candidate of this commit"
	@echo "make approved-manifest TAG=<tag>  fetch the list of digests that the message of <tag> names"
	@echo "make promote TAG=<tag>         give <tag> to the digests of that list, fails before any write when one is missing or differs"
	@echo "make publish-release TAG=<tag> NOTES=<file>  publish the GitHub Release with that list"
	@echo "make deploy-dev ENV_REPO_DIR=<clone> FROM=<rc> [CHART_REVISION=<commit>]  pin dev in the environment repository to the digests of <rc>"
	@echo "make promote-prod ENV_REPO_DIR=<clone>  copy the charts and digests of dev to prod in the environment repository, once their version is released"
	@echo "make up | down                 start or stop the local stack in infra/docker"
	@echo "make up STACK=top-up           start only the workloads the top-ups of make load use"
	@echo "make seed                      empty the databases of the stack, then fill it with the customers, accounts and transactions of scripts/stack/seed.json"
	@echo "make shop-key                  give the demo shop of the running stack a new API key, then revoke the key it had"
	@echo "make smoke                     drive the running stack end to end"
	@echo "make zap [ZAP_SITES=...]       OWASP ZAP baseline scan of the sites of the running stack, fails on a finding zap-baseline.json does not accept, reports in $(ZAP_REPORTS)"
	@echo "make traffic [TRAFFIC_ARGS=...] drive every flow at the rates of scripts/stack/traffic.json, then check the money"
	@echo "make load [LOAD_ARGS=...]      start one flow at a rate that goes up step by step and report what the stack completed"
	@echo "make e2e                       give the demo shop a key, drive the sites of the running stack in a browser, then delete its accounts"
	@echo "make k8s-up | k8s-down         start or delete the local kind cluster jaypay"
	@echo "make check-revgate             compare synthetic traces and metrics with revgate 0.7.0 in local Docker"
	@echo "make k8s-smoke                 drive the cluster end to end through its gateway"
	@echo "make k8s-argocd-ui            open a temporary local Argo CD dashboard with kind operator access"
	@echo "make k8s-oidc-check            check two test identities against local Argo CD and Keycloak"
	@echo "make k8s-gitops-check          prove that Argo CD follows a commit and reverts a manual change"
	@echo "make k8s-policy-check          prove that NetworkPolicy lets through the allowed calls and refuses the rest"
	@echo "make k8s-admission-check       prove that the API server warns about or refuses a pod that breaks a pod rule, as k8s-smoke does at its end"
	@echo "make cluster-up                hand K8S_CONTEXT to Argo CD for K8S_ENVIRONMENT (dev or prod), see deploy/README.md"
	@echo "make cluster-down              delete what JayPay runs in the cluster in K8S_CONTEXT, its load balancers and volumes"
	@echo "make network-policy            regenerate deploy/envs/*/network-policy/calls.yaml from the calls the workloads make"
	@echo "make dependency-images         write the image of each dependency in compose.yaml into deploy/envs/*/dependency"
	@echo "make compose-identity-config  prepare the local service identity rehearsal without starting it"
	@echo "make compose-identity-smoke   check the isolated jaypay-proven stack"
	@echo "make compose-identity-traffic drive the isolated jaypay-proven stack and check its ledger"
	@echo "make compose-rehearsal         start the isolated jaypay-rehearsal stack from nothing, pay merchants by batch on a moved clock, and remove it"
	@echo "make compose-rehearsal-down    remove the containers and the volumes of jaypay-rehearsal that a stopped run left"
	@echo "make gateway-config            regenerate infra/docker/gateway/config/gateway.yaml from the gateway chart"
	@echo "make diagrams                  redraw docs/diagrams/*.svg from the calls, compose.yaml and the code"
	@echo "make events                    write the events table of docs/events.md again from docs/events/asyncapi.json"
	@echo "make terraform-docs            rewrite the table of inputs and outputs in the README.md of each module of infra/terraform/modules"
	@echo "make lock                      refresh backend/Cargo.lock and frontend/package-lock.json"
	@echo "make release-branch VERSION=X.Y.Z  cut release/X.Y.Z from origin/main, Unreleased becomes X.Y.Z"

$(FRONTEND_DEPS): frontend/package-lock.json
	cd frontend && npm ci --no-audit --no-fund

ifeq ($(origin SERVICE),command line)
ifneq ($(words $(SERVICE)) $(filter $(SERVICE),$(SERVICES)),1 $(SERVICE))
$(error SERVICE=$(SERVICE) is no service of the backend, send one of: $(SERVICES))
endif

build:
	cd backend && cargo build --locked -p $(SERVICE)

test:
	cd backend && DOCKER_HOST=$${DOCKER_HOST:-$$(docker context inspect --format '{{.Endpoints.docker.Host}}')} cargo test --locked -p $(SERVICE)

image:
	docker build --pull --build-arg SERVICE=$(SERVICE) --build-arg "CRATES=-p $(SERVICE)" --tag jaypay/$(SERVICE) backend
else
build: $(FRONTEND_DEPS)
	cd backend && cargo build --locked --workspace
	cd frontend && npm run build

test: $(FRONTEND_DEPS)
	cd backend && DOCKER_HOST=$${DOCKER_HOST:-$$(docker context inspect --format '{{.Endpoints.docker.Host}}')} cargo test --locked --workspace
	cd frontend && npm test

image:
	$(error make image needs SERVICE=<name>, one of: $(SERVICES))
endif

coverage: $(FRONTEND_DEPS)
	cd frontend && npm test
	@python3 scripts/verify/coverage.py

verify:
	scripts/verify/verify.sh $(STEPS)

.PHONY: payment-budget
payment-budget:
	@python3 scripts/cluster/payment_budget.py

rollout-dev:
	@python3 scripts/cluster/rollout.py

rollout-dev-stage:
	@python3 scripts/cluster/rollout.py --stage

rollout-dev-stage-pods:
	@python3 scripts/cluster/rollout.py --stage-pods

rollout-dev-observe:
	@python3 scripts/cluster/dev_observer.py

rollout-dev-rollback:
	@python3 scripts/cluster/dev_rollback.py

verify-selftest:
	scripts/verify/verify-selftest.sh

images:
	@for service in $(SERVICES); do \
	  docker build --pull --build-arg SERVICE=$$service --tag jaypay/$$service backend || exit 1; \
	done
	@for app in $(FRONTEND_APPS); do \
	  docker build --pull --build-arg APP=$$app --tag jaypay/frontend-$$app frontend || exit 1; \
	done
	docker build --pull --tag jaypay/grafana infra/docker/grafana
	docker build --pull --tag jaypay/gateway infra/docker/gateway

scan:
	docker run --rm $(TRIVY_CACHE) -v "$(CURDIR):/repo" -w /repo $(TRIVY_IMAGE) fs --scanners vuln,misconfig --ignorefile .trivyignore.yaml .
	docker run --rm -v "$(CURDIR):/repo" -v "$(GIT_COMMON_DIR):$(GIT_COMMON_DIR):ro" $(GITLEAKS_IMAGE) git /repo --redact --verbose

scan-images:
	$(IMAGE_SCAN) --source docker $(addprefix jaypay/,$(IMAGES))

third-party-images:
	@scripts/verify/verify.sh render >/dev/null
	@python3 scripts/verify/image_scan.py list . build/charts $(REGISTRY)

.PHONY: runtime-image-evidence
runtime-image-evidence:
	@python3 scripts/verify/runtime_inventory.py --evidence

.PHONY: runtime-image-reports
runtime-image-reports:
	@python3 scripts/verify/runtime_reports.py "$(TRIVY_IMAGE)"

.PHONY: runtime-image-plan runtime-image-archive runtime-image-shared runtime-image-guards
runtime-image-plan:
	@python3 -B scripts/verify/runtime_plan.py

runtime-image-archive:
	@python3 -B scripts/verify/runtime_shared.py archive

runtime-image-shared:
	@python3 -B scripts/verify/runtime_shared.py

runtime-image-guards:
	@python3 -B scripts/verify/operator_guard.py

.PHONY: runtime-image-kind
runtime-image-kind:
	@python3 -B scripts/verify/runtime_kind.py

.PHONY: runtime-image-access
runtime-image-access:
	@python3 -B scripts/verify/runtime_access_replay.py

.PHONY: runtime-image-health
runtime-image-health:
	@python3 -B scripts/verify/runtime_health_replay.py

.PHONY: runtime-image-intake
runtime-image-intake:
	@python3 scripts/verify/runtime_intake_replay.py

.PHONY: runtime-image-recovery
runtime-image-recovery:
	@python3 scripts/verify/runtime_notice_recovery.py

.PHONY: runtime-image-delivery
runtime-image-delivery:
	@python3 scripts/verify/runtime_delivery_replay.py

runtime-image-notices:
	@python3 scripts/verify/runtime_inventory.py --notices

.PHONY: runtime-image-operator
runtime-image-operator:
	@scripts/verify/verify.sh operator_rehearsal

.PHONY: runtime-image-rollout
runtime-image-rollout:
	@python3 scripts/verify/runtime_rollout.py

runtime-image-inventory:
	@python3 scripts/verify/runtime_inventory.py

scan-third-party-images:
	@images="$(THIRD_PARTY_IMAGES)"; \
	if [ -z "$$images" ]; then \
	  scripts/verify/verify.sh render >/dev/null && images=$$(python3 scripts/verify/image_scan.py list . build/charts $(REGISTRY)) || exit 1; \
	fi; \
	$(IMAGE_SCAN) --source remote --platform $(THIRD_PARTY_PLATFORM) $(if $(RELEASED_IMAGES),--released-exceptions $(RELEASED_EXCEPTIONS) $(addprefix --released=,$(RELEASED_IMAGES))) $$images

scan-release-images:
	@test -n "$(RELEASE)" || { echo "usage: make scan-release-images RELEASE=<vX.Y.Z>, no tag v* found"; exit 2; }
	$(IMAGE_SCAN) --source remote --platform $(THIRD_PARTY_PLATFORM) --ours $(REGISTRY) $(foreach image,$(filter-out gateway,$(IMAGES)),$(REGISTRY)/jaypay-rs-$(image):$(RELEASE))

image-fingerprint save-images load-images:
	@python3 scripts/release/image_handoff.py $@ $(filter-out gateway,$(IMAGES))

scan-notice:
	@python3 scripts/release/image_handoff.py $@ $(IMAGES)

push:
	@test -n "$(TAG)" || { echo "usage: make push TAG=<tag>"; exit 2; }
	@for name in $(filter-out gateway,$(IMAGES)); do \
	  docker tag jaypay/$$name $(REGISTRY)/jaypay-rs-$$name:$(TAG) && \
	  docker push $(if $(ARCH),--platform linux/$(ARCH)) $(REGISTRY)/jaypay-rs-$$name:$(TAG) || exit 1; \
	done

ARCHITECTURES ?= amd64 arm64

push-manifest:
	@test -n "$(TAG)" || { echo "usage: make push-manifest TAG=<tag>"; exit 2; }
	@for name in $(filter-out gateway,$(IMAGES)); do \
	  docker buildx imagetools create --tag $(REGISTRY)/jaypay-rs-$$name:$(TAG) \
	    $(foreach arch,$(ARCHITECTURES),$(REGISTRY)/jaypay-rs-$$name:$(TAG)-$(arch)) || exit 1; \
	done

subjects:
	@test -n "$(TAG)" || { echo "usage: make subjects TAG=<tag>"; exit 2; }
	@python3 scripts/release/release_candidate.py subjects $(REGISTRY) $(TAG) $(filter-out gateway,$(IMAGES))

SBOM_DIR ?= build/sbom
SBOM_FORMATS := cyclonedx spdx-json

sboms:
	@test -n "$(IMAGE)" && test -n "$(NAME)" || { echo "usage: make sboms IMAGE=<repository>@<digest> NAME=<file name>"; exit 2; }
	@mkdir -p $(SBOM_DIR)
	@for format in $(SBOM_FORMATS); do \
	  docker run --rm $(TRIVY_CACHE) -v "$(abspath $(SBOM_DIR)):/out" $(TRIVY_IMAGE) image --quiet --image-src remote \
	    --format $$format --output /out/$(NAME).$$format.json $(IMAGE) || exit 1; \
	done

CHARTS := $(sort $(filter-out deploy/charts/gitops,$(wildcard deploy/charts/*)))

.PHONY: verify-dev-readiness
verify-dev-readiness:
	python3 scripts/release/dev_readiness.py

.PHONY: verify-gitops-parity
verify-gitops-parity:
	python3 scripts/cluster/gitops_parity.py

.PHONY: verify-oci
verify-oci:
	python3 scripts/release/argo-oci.py

push-charts:
	@test -n "$(TAG)" || { echo "usage: make push-charts TAG=<version>"; exit 2; }
	scripts/release/push-charts.sh $(REGISTRY) $(TAG) $(CHARTS)

RELEASE_MANIFEST ?= build/release/release-manifest.json

release-manifest:
	@test -n "$(VERSION)" && test -n "$(RUN)" && test -n "$(ATTEMPT)" || { echo "usage: make release-manifest VERSION=<X.Y.Z> RUN=<run id> ATTEMPT=<number>"; exit 2; }
	@python3 scripts/release/release_publication.py build $(REGISTRY) $(VERSION) $(RUN) $(ATTEMPT) $(RELEASE_MANIFEST) $(filter-out gateway,$(IMAGES)) --charts $(notdir $(CHARTS))

approved-manifest:
	@test -n "$(TAG)" || { echo "usage: make approved-manifest TAG=<vX.Y.Z>"; exit 2; }
	python3 scripts/release/release_publication.py approved $(GITHUB_REPOSITORY) $(TAG) $(dir $(RELEASE_MANIFEST))

promote:
	@test -n "$(TAG)" || { echo "usage: make promote TAG=<vX.Y.Z>, after make approved-manifest"; exit 2; }
	python3 scripts/release/release_publication.py promote $(REGISTRY) $(GITHUB_REPOSITORY) $(TAG) $(RELEASE_MANIFEST) $(filter-out gateway,$(IMAGES))

publish-release:
	@test -n "$(TAG)" && test -n "$(NOTES)" || { echo "usage: make publish-release TAG=<vX.Y.Z> NOTES=<file>, after make promote"; exit 2; }
	python3 scripts/release/release_publication.py publish $(GITHUB_REPOSITORY) $(TAG) $(NOTES) $(RELEASE_MANIFEST)

deploy-dev:
	@test -n "$(ENV_REPO_DIR)" && test -n "$(FROM)" || { echo "usage: make deploy-dev ENV_REPO_DIR=<clone of the environment repository> FROM=<release candidate tag> [CHART_REVISION=<commit>]"; exit 2; }
	python3 scripts/release/promotion.py deploy --registry $(REGISTRY) --repository $(GITHUB_REPOSITORY) --body build/promotion/dev.md \
	  $(if $(CHART_REVISION),--chart-revision $(CHART_REVISION)) $(ENV_REPO_DIR) dev $(FROM)

promote-prod:
	@test -n "$(ENV_REPO_DIR)" || { echo "usage: make promote-prod ENV_REPO_DIR=<clone of the environment repository>"; exit 2; }
	python3 scripts/release/promotion.py promote --registry $(REGISTRY) --repository $(GITHUB_REPOSITORY) --body build/promotion/prod.md \
	  $(ENV_REPO_DIR) dev prod

infra/docker/.env: infra/docker/.env.example
	python3 scripts/stack/init-env.py

STACK_top-up := gateway membership-service banking-service money-service wallet-service prometheus
STACK_NAMES := top-up

up-prebuilt: infra/docker/.env
	cd infra/docker && docker compose build otel-collector && docker compose up -d --no-build --wait --remove-orphans
	scripts/stack/wait-for-gateway.sh

up: infra/docker/.env
ifeq ($(STACK),)
	cd infra/docker && docker compose up -d --build --wait --remove-orphans
	scripts/stack/wait-for-gateway.sh
else ifneq ($(filter $(STACK),$(STACK_NAMES)),)
	cd infra/docker && docker compose up -d --build --wait $(STACK_$(STACK))
else
	@echo "STACK=$(STACK) is not a set of workloads. The sets: $(STACK_NAMES)" >&2; exit 2
endif

SEED_VOLUMES := postgres-18-data kafka-data clickhouse-data

seed: infra/docker/.env
	cd infra/docker && docker compose down && docker volume rm -f $(addprefix jaypay_,$(SEED_VOLUMES)) && docker compose up -d --build --wait --remove-orphans
	scripts/stack/wait-for-gateway.sh
	python3 scripts/stack/seed.py

shop-key: infra/docker/.env
	python3 scripts/stack/shop_key.py issue
	cd infra/docker && docker compose up -d --wait shop-server
	python3 scripts/stack/shop_key.py retire

smoke:
	scripts/stack/smoke.sh

zap:
	scripts/verify/pull-image.sh $(ZAP_IMAGE)
	python3 scripts/stack/zap_baseline.py --zap $(ZAP_IMAGE) --baseline zap-baseline.json --out $(ZAP_REPORTS) $(ZAP_SITES)

traffic:
	python3 scripts/stack/traffic.py --env-file infra/docker/.env $(TRAFFIC_ARGS)

load:
	python3 scripts/stack/load.py --env-file infra/docker/.env $(LOAD_ARGS)

e2e: $(FRONTEND_DEPS)
	scripts/stack/e2e.sh

down:
	cd infra/docker && docker compose down

k8s-up: infra/docker/.env images
	scripts/cluster/k8s.sh up

.PHONY: check-revgate
check-revgate:
	@env -i PATH="$$PATH" HOME="$$HOME" DOCKER_HOST="$$DOCKER_HOST" DOCKER_CONTEXT="$$DOCKER_CONTEXT" DOCKER_CONFIG="$$DOCKER_CONFIG" bash scripts/verify/check-revgate.sh

k8s-smoke:
	scripts/cluster/k8s.sh smoke

k8s-argocd-ui:
	python3 scripts/cluster/argocd_ui.py

k8s-oidc-check: $(FRONTEND_DEPS)
	@env -i PATH="$$PATH" HOME="$$HOME" node frontend/e2e/argocd-oidc.ts < build/argocd-oidc.env

k8s-gitops-check:
	scripts/cluster/k8s.sh gitops-check

k8s-policy-check:
	scripts/cluster/k8s.sh policy-check

k8s-admission-check:
	scripts/cluster/k8s.sh admission-check

k8s-down:
	scripts/cluster/k8s.sh down

cluster-up:
	scripts/cluster/cluster.sh up

cluster-down:
	scripts/cluster/cluster.sh down

network-policy:
	scripts/verify/verify.sh render
	python3 scripts/verify/check-deploy.py . build/charts --write-network-policy

dependency-images:
	python3 scripts/verify/check-deploy.py . build/charts --write-dependency-images

.PHONY: compose-identity-config compose-identity-smoke compose-identity-traffic compose-rehearsal compose-rehearsal-down
COMPOSE_IDENTITY_PROJECT := jaypay-proven
COMPOSE_IDENTITY_OVERLAY := build/compose-identity.json
compose-rehearsal: override COMPOSE_IDENTITY_PROJECT := jaypay-rehearsal
compose-rehearsal: override COMPOSE_IDENTITY_OVERLAY := build/rehearsal-identity.json
compose-identity-config compose-rehearsal:
	@mkdir -p build
	@set -e; tmp=$$(mktemp build/compose-identity.XXXXXX); trap 'rm -f "$$tmp" "$$tmp.yaml"' EXIT; \
		docker run --rm --network none -v "$(CURDIR)/deploy/charts/gateway:/chart:ro" -v "$(CURDIR)/infra/docker/gateway/values.yaml:/values.yaml:ro" "$$(sed -n 's/^HELM_IMAGE=//p' scripts/verify/verify.sh)" template gateway /chart -f /values.yaml --set composeIdentity=true >"$$tmp.yaml"; \
		docker compose --env-file infra/docker/.env.example -p $(COMPOSE_IDENTITY_PROJECT) -f infra/docker/compose.yaml config --format json | python3 scripts/stack/compose_identity.py "$$tmp.yaml" $(COMPOSE_IDENTITY_PROJECT) >"$$tmp"; \
		docker compose --env-file infra/docker/.env.example -p $(COMPOSE_IDENTITY_PROJECT) -f infra/docker/compose.yaml -f "$$tmp" config --quiet; \
		mv "$$tmp" $(COMPOSE_IDENTITY_OVERLAY)
	@$(if $(filter compose-rehearsal,$@),python3 scripts/stack/rehearsal.py $(REHEARSAL_ARGS))

compose-rehearsal-down:
	python3 scripts/stack/rehearsal.py --down

compose-identity-smoke:
	scripts/stack/smoke.sh --compose-identity

compose-identity-traffic:
	python3 scripts/stack/traffic.py --compose-identity $(TRAFFIC_ARGS)

gateway-config:
	scripts/verify/verify.sh render
	python3 scripts/verify/check-deploy.py . build/charts --write-gateway-config

diagrams:
	python3 scripts/verify/check-docs.py . --write-diagrams

events:
	python3 scripts/verify/events.py . --write

terraform-docs:
	scripts/verify/verify.sh terraform_docs

lock:
	cd backend && cargo update --workspace
	cd frontend && npm install --package-lock-only --no-audit --no-fund

release-branch:
	@echo "$(VERSION)" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$$' || { echo "usage: make release-branch VERSION=X.Y.Z"; exit 2; }
	@git diff --quiet HEAD -- && git diff --cached --quiet -- || { echo "release-branch: commit or stash these changes first, the release commit would take them along:"; git status --short --untracked-files=no; exit 2; }
	git fetch origin main
	mkdir -p build && git show origin/main:CHANGELOG.md >build/release-CHANGELOG.md
	python3 scripts/verify/changelog.py release build/release-CHANGELOG.md $(VERSION) $$(date +%F)
	git switch --no-track --create release/$(VERSION) origin/main
	python3 scripts/verify/changelog.py release CHANGELOG.md $(VERSION) $$(date +%F)
	git commit --quiet --message "chore: release $(VERSION)" -- CHANGELOG.md
	@echo "Created release/$(VERSION) with its release commit. Push it with: git push -u origin release/$(VERSION)"

.PHONY: knowledge
knowledge:
	cd backend && cargo test --offline --locked --manifest-path ../agent/Cargo.toml -- --show-output

.PHONY: knowledge-search
knowledge-search:
	cd backend && cargo run --offline --locked --quiet --manifest-path ../agent/Cargo.toml

.PHONY: knowledge-manual
knowledge-manual:
	cd backend && cargo run --offline --locked --quiet --manifest-path ../agent/Cargo.toml -- manual

.PHONY: knowledge-vectors
knowledge-vectors:
	@python3 agent/agents/knowledge/examples/encode.py

.PHONY: knowledge-benchmark
knowledge-benchmark:
	@cd backend && cargo run --offline --locked --quiet --manifest-path ../agent/Cargo.toml --example retrieval

.PHONY: knowledge-review
knowledge-review:
	cd backend && cargo run --offline --locked --quiet --manifest-path ../agent/Cargo.toml -- review
