#!/usr/bin/env bash
set -uo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root" || exit 1

TERRAFORM_IMAGE=hashicorp/terraform:1.17.2@sha256:6e9c1e647c31a960dc9b59e13272f9111d90010c10b717f77ffb324767660475
TERRAFORM_DOCS_IMAGE=quay.io/terraform-docs/terraform-docs:0.25.1@sha256:7b2a74a2b9a9e6af41200335da47b73a64c39a0edd5afb91bc921f0a77eae681
ACTIONLINT_IMAGE=rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667
ZIZMOR_IMAGE=ghcr.io/zizmorcore/zizmor:1.33.1@sha256:ecd3ffe6158de1322e05a044ed43749bee12b1dccb7e1a7859bc6ac4b2a1c516
HELM_IMAGE=alpine/helm:4.3.2@sha256:a3b9d617c0c30a6c488cebb429c4ba83995a26dc2184599af5fd408a361b2e67
KUBECONFORM_IMAGE=ghcr.io/yannh/kubeconform:v0.8.0@sha256:faffaf43f95aa6425306e1ab8d6fcad72acb9049158f38e574c085ea1ec0f64e
KUBECTL_IMAGE=registry.k8s.io/kubectl:v1.34.9@sha256:06a7ce6adc8e89486cedf0afe1e818c10e1f4da2d45493bf2ee87336838e3187
KUBERNETES_VERSION=$(sed -n 's/^kubernetes_version=v//p' scripts/cluster/k8s.sh)
ARGOCD_VERSION=v3.6.7
ARGOCD_IMAGE=quay.io/argoproj/argocd:$ARGOCD_VERSION@sha256:a7a33ec4006a976e962585ba7333777e5c065ba92e7860b4d5f8a91f6e826910
ARGOCD_INSTALL_SHA256=4ef58c3726ada9932de025ac6891cf473e2aefacfbf4d70b63a44f287947094f
ENVOY_GATEWAY_VERSION=v1.10.1
ENVOY_GATEWAY_INSTALL_SHA256=fee298f4b50aecf1e61a356ca89df7efa12b07e897ed1e1a86f57e9fbe0ffb70
ESO_VERSION=v2.15.0
ESO_INSTALL_SHA256=34cf25e951da2aeefe465e6767036272a1db1f713b9be6a1b7bc811ae9a739c2
KYVERNO_CHART_VERSION=3.10.0
KYVERNO_CHART_SHA256=55961392dc0821eb367323f0e9585c061dd4407ef7ada921bd56ea1642c2a301
RUST_IMAGE=rust:1.100.0-bookworm@sha256:75d26c23c24cc6ea1cdabf0714a6bff8fd7bf3248716043fd7ae86dac7f41b94
CARGO_DENY_VERSION=0.22.2
CARGO_DENY_SHA256_AARCH64=e35a08517fd126a360361b316af76fbbbb55e608ce765010a9b5a537851b80fd
CARGO_DENY_SHA256_X86_64=9f831cfb5d03a5093c0810091a7bd3b5e4724a1288cbe5718d8ce8cef2590adf
JAVA_IMAGE=eclipse-temurin:21.0.9_10-jre@sha256:d45e4719da1774b3abde398867f78a6d9b9afe4265f574f3d54062f6daeb00b3
TLA_TOOLS_VERSION=v1.7.4
TLA_TOOLS_SHA256=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
ALL_STEPS=(changelog migrations docs english env scripts models terraform actionlint charts dependencies npm frontend backend)

step_changelog() {
  python3 scripts/verify/changelog.py check CHANGELOG.md &&
    { [ -z "${CHANGELOG_BASE:-}" ] || python3 scripts/verify/changelog.py entry CHANGELOG.md "$CHANGELOG_BASE"; }
}

step_migrations() {
  python3 scripts/verify/check-migrations.py .
}

step_docs() {
  python3 scripts/verify/check-conflict-markers.py . &&
    python3 scripts/verify/check-docs.py . &&
    python3 scripts/verify/events.py . &&
    python3 scripts/verify/architecture_views.py .
}

step_english() {
  python3 scripts/verify/check-english.py .
}

step_env() {
  python3 scripts/verify/check-env.py .
}

step_scripts() {
  for folder in verify stack cluster release; do
    (cd "scripts/$folder" && python3 -m unittest discover --pattern 'test_*.py') || return 1
  done &&
    python3 scripts/verify/image_scan.py check image-exceptions.json
}

step_models() {
  local cache jar work
  cache=${INSTALL_CACHE:-$root/build/install}
  jar=$cache/tla2tools-$TLA_TOOLS_VERSION-$TLA_TOOLS_SHA256.jar
  work=$root/build/models
  mkdir -p "$cache" || return
  if [ ! -f "$jar" ]; then
    curl -fsSL --retry 3 --retry-all-errors -o "$jar.part.$$" \
      "https://github.com/tlaplus/tlaplus/releases/download/$TLA_TOOLS_VERSION/tla2tools.jar" && mv "$jar.part.$$" "$jar" || return
  fi
  echo "$TLA_TOOLS_SHA256  $jar" | shasum -a 256 -c --quiet - ||
    { echo "models: the TLA+ tools of $TLA_TOOLS_VERSION do not match their pinned SHA-256" >&2; return 1; }
  scripts/verify/pull-image.sh "$JAVA_IMAGE" || return
  rm -rf "$work" && python3 scripts/verify/models.py prepare docs/models "$work" || return
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp \
    -v "$jar:/tla2tools.jar:ro" -v "$work:/work" -w /work "$JAVA_IMAGE" \
    sh -c 'for run in */*/; do (cd "$run" && java -XX:+UseParallelGC -Xmx960m -cp /tla2tools.jar tlc2.TLC -workers 1 -deadlock -metadir "/tmp/tlc/$run" "$(cat module)" >log.txt 2>&1); done; true' || return
  python3 scripts/verify/models.py judge docs/models "$work" &&
    python3 docs/models/settlement-gate/dispatch_policy.py
}

terraform_run() {
  local dir=$1
  shift
  scripts/verify/pull-image.sh "$TERRAFORM_IMAGE" || return
  docker run --rm --user "$(id -u):$(id -g)" -e CHECKPOINT_DISABLE=1 \
    -v "$root/infra/terraform:/tf" -w "/tf/$dir" "$TERRAFORM_IMAGE" "$@"
}

terraform_docs_run() {
  scripts/verify/pull-image.sh "$TERRAFORM_DOCS_IMAGE" || return
  docker run --rm --user "$(id -u):$(id -g)" -v "$root/infra/terraform:/tf" -w /tf "$TERRAFORM_DOCS_IMAGE" "$@"
}

step_terraform_docs() {
  local dir
  for dir in infra/terraform/modules/*/; do
    terraform_docs_run -c terraform-docs.yml "${dir#infra/terraform/}" || return
  done
}

terraform_documented() {
  local dir
  for dir in infra/terraform/modules/*/; do
    dir=${dir%/}
    terraform_docs_run json "${dir#infra/terraform/}" | python3 scripts/verify/terraform_descriptions.py "$dir" &&
      terraform_docs_run -c terraform-docs.yml --output-check "${dir#infra/terraform/}" || return
  done
}

step_terraform() {
  local dir
  terraform_run . fmt -check -recursive -diff || return
  terraform_documented || return
  for dir in infra/terraform/modules/*/ infra/terraform/examples/*/; do
    dir=${dir#infra/terraform/}
    terraform_run "$dir" init -backend=false -input=false -no-color >/dev/null &&
      terraform_run "$dir" validate -no-color &&
      terraform_run "$dir" test -no-color || return
  done
}

step_actionlint() {
  local workflows=(.github/workflows/*.yml)
  scripts/verify/pull-image.sh "$ACTIONLINT_IMAGE" || return
  docker run --rm -v "$root:/repo" -w /repo "$ACTIONLINT_IMAGE" -color -config-file .github/actionlint.yaml "${workflows[@]}" || return
  python3 scripts/verify/security_workflow.py "$root" || return
  scripts/verify/pull-image.sh "$ZIZMOR_IMAGE" || return
  docker run --rm -v "$root:/repo:ro" -w /repo "$ZIZMOR_IMAGE" --offline --no-progress --color never --config .github/zizmor.yml .github/workflows .github/actions
}

step_operator_rehearsal() {
  local version=0.39.0
  local chart="$root/build/install/trivy-operator-$version.tgz"
  local url="https://github.com/aquasecurity/helm-charts/releases/download/trivy-operator-$version/trivy-operator-$version.tgz"
  local check=scripts/verify/operator_rehearsal.py
  pinned_download trivy-operator chart "$version" "$(python3 "$check" checksum)" "$url" "$chart" &&
    python3 "$check" inputs "$chart" &&
    scripts/verify/pull-image.sh "$HELM_IMAGE" &&
    docker run --rm --network none -v "$chart:/chart.tgz:ro" -v "$root/deploy/examples/trivy-operator/values.json:/values.json:ro" \
      "$HELM_IMAGE" template trivy-operator /chart.tgz --namespace trivy-system --include-crds --values /values.json |
      python3 "$check" render
}

pinned_download() {
  local name=$1 file=$2 version=$3 sha256=$4 url=$5 path=$6
  mkdir -p "$(dirname "$path")" || return
  if [ ! -f "$path" ]; then
    curl -fsSL --retry 3 --retry-all-errors -o "$path.part.$$" "$url" && mv "$path.part.$$" "$path" || return
  fi
  echo "$sha256  $path" | shasum -a 256 -c --quiet - ||
    { echo "$name: $file of $version does not match its pinned SHA-256" >&2; return 1; }
}

overlays() {
  local name=$1 file=$2 version=$3 install=$4 out=$5 overlay stage status image shared
  mkdir -p "$out" build/install || return
  scripts/verify/pull-image.sh "$KUBECTL_IMAGE" || return
  for overlay in deploy/"$name"/*/; do
    stage=$(mktemp -d build/install/stage.XXXXXX) || return
    for shared in deploy/"$name"/*.yaml; do
      [ -e "$shared" ] && [ "$(basename "$shared")" != values.yaml ] && { cp "$shared" "$stage/" || return; }
    done
    cp "$overlay"* "$stage/" && cp "$install" "$stage/$file" &&
      docker run --rm -v "$root/$stage:/overlay:ro" "$KUBECTL_IMAGE" kustomize /overlay >"$out/$(basename "$overlay").yaml"
    status=$?
    rm -rf "$stage"
    [ "$status" -eq 0 ] || return "$status"
    for image in $(sed -n 's/^ *-* *image: *//p' "$install" | tr -d '"' | sort -u); do
      grep -qF "$image" "$out/$(basename "$overlay").yaml" ||
        { echo "$name: $overlay does not run $image, the image that $file of $version names" >&2; return 1; }
    done
  done
}

pinned_install() {
  local name=$1 file=$2 version=$3 sha256=$4 url=$5 out=$6
  local install=${INSTALL_CACHE:-$root/build/install}/$name-$version.yaml
  pinned_download "$name" "$file" "$version" "$sha256" "$url" "$install" &&
    overlays "$name" "$file" "$version" "$install" "$out"
}

pinned_chart() {
  local name=$1 version=$2 sha256=$3 url=$4 out=$5 namespace=$6 rendered
  local chart=${INSTALL_CACHE:-$root/build/install}/$name-$version.tgz install=build/install/$name-$version.yaml
  local overlaid=build/install/$name-overlays
  pinned_download "$name" "the chart" "$version" "$sha256" "$url" "$chart" &&
    scripts/verify/pull-image.sh "$HELM_IMAGE" &&
    docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$chart:/chart.tgz:ro" -v "$root/deploy/$name:/values:ro" \
      "$HELM_IMAGE" template "$name" /chart.tgz --namespace "$namespace" --no-hooks --values /values/values.yaml >"$install" &&
    rm -rf "$overlaid" && overlays "$name" "$name.yaml" "$version" "$install" "$overlaid" || return
  for rendered in "$overlaid"/*.yaml; do
    mkdir -p "$out/$name-$(basename "$rendered" .yaml)" && mv "$rendered" "$out/$name-$(basename "$rendered" .yaml)/$name.yaml" || return
  done
}

step_render() {
  local out=build/charts
  rm -rf "$out" && mkdir -p "$out" &&
    pinned_install argocd core-install.yaml "$ARGOCD_VERSION" "$ARGOCD_INSTALL_SHA256" \
      "https://raw.githubusercontent.com/argoproj/argo-cd/$ARGOCD_VERSION/manifests/core-install.yaml" "$out/argocd" &&
    pinned_install envoy-gateway install.yaml "$ENVOY_GATEWAY_VERSION" "$ENVOY_GATEWAY_INSTALL_SHA256" \
      "https://github.com/envoyproxy/gateway/releases/download/$ENVOY_GATEWAY_VERSION/install.yaml" "$out/envoy-gateway" &&
    pinned_install external-secrets external-secrets.yaml "$ESO_VERSION" "$ESO_INSTALL_SHA256" \
      "https://github.com/external-secrets/external-secrets/releases/download/$ESO_VERSION/external-secrets.yaml" "$out/external-secrets" &&
    pinned_chart kyverno "$KYVERNO_CHART_VERSION" "$KYVERNO_CHART_SHA256" \
      "https://kyverno.github.io/kyverno/kyverno-$KYVERNO_CHART_VERSION.tgz" "$out" kyverno &&
    python3 scripts/verify/environment-repository-values.py . build/environment-repository &&
    scripts/verify/pull-image.sh "$HELM_IMAGE" &&
    docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$root:/repo" -w /repo \
      --entrypoint sh "$HELM_IMAGE" scripts/verify/render-charts.sh "$out" build/environment-repository &&
    mkdir -p "$out/cluster" && cp deploy/cluster/*.yaml "$out/cluster/"
}

kubernetes_schemas() {
  local out=$1 schemas=$2 kept=${INSTALL_CACHE:-$root/build/install}/kubernetes-schemas-$KUBERNETES_VERSION used schema status attempt
  mkdir -p "$kept" && scripts/verify/pull-image.sh "$KUBECONFORM_IMAGE" && used=$(mktemp -d "$kept.XXXXXX") || return
  for attempt in 1 2 3 4 5; do
    cp -R "$kept/." "$used/" || return
    status=0
    docker run --rm --user "$(id -u):$(id -g)" -v "$root/$out:/rendered:ro" -v "$root/$schemas:/schemas:ro" -v "$used:/kept" "$KUBECONFORM_IMAGE" \
      -strict -summary -cache /kept -kubernetes-version "$KUBERNETES_VERSION" -ignore-filename-pattern '\.json$' -skip CustomResourceDefinition \
      -schema-location '/schemas/{{.Group}}/{{.ResourceKind}}_{{.ResourceAPIVersion}}.json' -schema-location default /rendered >"$used.txt" 2>&1 || status=$?
    for schema in "$used"/*; do
      [ ! -f "$schema" ] || mv -f "$schema" "$kept/" || return
    done
    [ "$status" != 0 ] && [ "$attempt" != 5 ] && grep -q 'failed downloading schema' "$used.txt" || break
    echo "verify: a schema of Kubernetes was not downloaded, attempt $attempt of 5" >&2
    sleep $((attempt * 10))
  done
  cat "$used.txt"
  rm -rf "$used" "$used.txt"
  return "$status"
}

step_charts() {
  local out=build/charts schemas=build/install/schemas
  rm -rf "$schemas" && step_render &&
    python3 scripts/verify/crd-schemas.py "$out/argocd.json" "$schemas" &&
    python3 scripts/verify/crd-schemas.py "$out/envoy-gateway.json" "$schemas" &&
    python3 scripts/verify/crd-schemas.py "$out/external-secrets.json" "$schemas" &&
    python3 scripts/verify/crd-schemas.py "$out/kyverno-cluster.json" "$schemas" &&
    kubernetes_schemas "$out" "$schemas" &&
    python3 scripts/verify/check-deploy.py . "$out" &&
    python3 scripts/verify/check-collector-logs.py . "$out" &&
    scripts/verify/pull-image.sh "$ARGOCD_IMAGE" &&
    docker run --rm --network none --read-only --tmpfs /tmp --entrypoint sh \
      -v "$root/deploy/examples/argocd:/example:ro" -v "$root/scripts/verify/check-argocd-rbac.sh:/check.sh:ro" \
      -v "$root/deploy/envs/dev:/workloads:ro" "$ARGOCD_IMAGE" /check.sh "$ARGOCD_VERSION" &&
    prometheus_rules &&
    python3 scripts/verify/alert_rules.py . &&
    bash scripts/verify/check-alert-delivery.sh
}

prometheus_rules() {
  local image
  image=$(sed -n 's/^ *image: *\(prom\/prometheus:.*\)$/\1/p' infra/docker/compose.yaml)
  [ -n "$image" ] || { echo "verify: infra/docker/compose.yaml runs no prom/prometheus image" >&2; return 1; }
  scripts/verify/pull-image.sh "$image" || return
  docker run --rm --entrypoint promtool -v "$root/infra/docker/prometheus:/config:ro" -w /config "$image" check config --lint-fatal prometheus.yml &&
    docker run --rm --entrypoint promtool -v "$root/infra/docker/prometheus:/config:ro" -w /config "$image" test rules alerts.test.yml
}

step_dependencies() {
  local arch sha256 cache archive name
  scripts/verify/pull-image.sh "$RUST_IMAGE" || return
  arch=$(docker run --rm "$RUST_IMAGE" uname -m) || return
  case $arch in
    aarch64) sha256=$CARGO_DENY_SHA256_AARCH64 ;;
    x86_64) sha256=$CARGO_DENY_SHA256_X86_64 ;;
    *) echo "verify: no cargo-deny archive is pinned for $arch" >&2; return 1 ;;
  esac
  cache=${INSTALL_CACHE:-$root/build/install}
  name=cargo-deny-$CARGO_DENY_VERSION-$arch-unknown-linux-musl
  archive=$cache/$name.tar.gz
  mkdir -p "$cache/cargo-deny-home" || return
  if [ ! -f "$archive" ]; then
    curl -fsSL --retry 3 --retry-all-errors -o "$archive.part.$$" \
      "https://github.com/EmbarkStudios/cargo-deny/releases/download/$CARGO_DENY_VERSION/$name.tar.gz" && mv "$archive.part.$$" "$archive" || return
  fi
  echo "$sha256  $archive" | shasum -a 256 -c --quiet - ||
    { echo "cargo-deny: the archive of $CARGO_DENY_VERSION for $arch does not match its pinned SHA-256" >&2; return 1; }
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -e CARGO_HOME=/cargo-home \
    -v "$archive:/cargo-deny.tar.gz:ro" -v "$cache/cargo-deny-home:/cargo-home" -v "$root/backend:/backend:ro" -w /backend "$RUST_IMAGE" \
    sh -c 'tar -xzf /cargo-deny.tar.gz -C /tmp --strip-components 1 && /tmp/cargo-deny --locked check'
}

step_npm() {
  python3 scripts/verify/npm_packages.py frontend || return
  (cd frontend && npm audit --package-lock-only --no-fund)
}

step_frontend() {
  (cd frontend && npm ci --no-audit --no-fund && npm run lint && npm test && npm run build)
}

docker_host() {
  [ -n "${DOCKER_HOST:-}" ] || DOCKER_HOST=$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null) || true
  [ -z "${DOCKER_HOST:-}" ] || export DOCKER_HOST
}

backend_packages() {
  if [ -n "${VERIFY_BACKEND_PACKAGES:-}" ]; then
    echo "$VERIFY_BACKEND_PACKAGES"
  elif [ "${VERIFY_BACKEND:-$([ -n "${CI:-}" ] && echo all || echo affected)}" = all ]; then
    echo all
  else
    python3 scripts/verify/affected_crates.py . "${VERIFY_BACKEND_BASE:-origin/main}"
  fi
}

step_backend() {
  local scope=(--workspace) linted package packages
  packages=$(backend_packages) || return
  if [ -z "$packages" ]; then
    echo "no backend crate changed against ${VERIFY_BACKEND_BASE:-origin/main}; VERIFY_BACKEND=all tests them all"
    return 0
  fi
  if [ "$packages" != all ]; then
    echo "backend crates: $packages"
    scope=()
    for package in $packages; do scope+=(-p "$package"); done
  fi
  linted=("${scope[@]}")
  for package in ${VERIFY_BACKEND_EXCLUDE:-}; do scope+=(--exclude "$package"); done
  local crates=("${scope[@]}") share=() targets
  if [ -n "${VERIFY_BACKEND_SHARE:-}" ]; then
    targets=$(python3 scripts/verify/backend_shares.py . "$VERIFY_BACKEND_SHARE" $packages) || return
    read -ra share <<<"$targets"
    echo "backend tests: the share $VERIFY_BACKEND_SHARE of $packages"
    scope+=("${share[@]}")
  fi
  docker_host
  bash scripts/verify/remove-left-test-containers.sh || return
  (cd backend && rm -rf target/skeleton && sh skeleton.sh target/skeleton && cargo fetch --locked --quiet --manifest-path target/skeleton/Cargo.toml) || return
  if [ -z "${VERIFY_BACKEND_PACKAGES:-}" ]; then
    (cd backend && cargo fmt --all --check && cargo clippy --locked "${linted[@]}" --all-targets -- -D warnings) || return
  fi
  (cd backend && cargo test --locked "${scope[@]}" --no-run && python3 ../scripts/verify/deadline.py "${VERIFY_TEST_DEADLINE:-2700}" cargo test --locked "${scope[@]}") || return
  if [ -n "${VERIFY_BACKEND_SHARE:-}" ] && [ "${VERIFY_BACKEND_SHARE%%/*}" = 1 ]; then
    (cd backend && cargo test --locked "${crates[@]}" --doc)
  fi
}

steps=("$@")
[ ${#steps[@]} -gt 0 ] || steps=("${ALL_STEPS[@]}")
for step in "${steps[@]}"; do
  declare -F "step_$step" >/dev/null || { echo "unknown step: $step (known: ${ALL_STEPS[*]})" >&2; exit 2; }
done

failed=()
timings=()
for step in "${steps[@]}"; do
  echo "==> $step"
  started=$SECONDS
  if "step_$step"; then
    echo "<== $step ok"
  else
    echo "<== $step FAILED"
    failed+=("$step")
  fi
  timings+=("$step $((SECONDS - started))s")
done
printf 'took: %s\n' "${timings[@]}"

if [ ${#failed[@]} -gt 0 ]; then
  echo "FAILED: ${failed[*]}"
  exit 1
fi
echo "PASSED: ${steps[*]}"
