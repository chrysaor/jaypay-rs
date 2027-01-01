#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
context=${K8S_CONTEXT:-}
timeout=${K8S_TIMEOUT:-1800}
poll_seconds=${K8S_POLL_SECONDS:-180}
state=build/cluster
environments=$root/$state/environments
argocd_install=build/charts/argocd/cluster.yaml
operator_install=build/charts/external-secrets/cluster.yaml
kyverno_install=build/charts/kyverno-cluster/kyverno.yaml
app_env=${K8S_ENVIRONMENT:-}
envs=(platform "$app_env")
helm_image=$(sed -n 's/^HELM_IMAGE=//p' scripts/verify/verify.sh)

log() { echo "cluster: $*"; }
fail() { echo "cluster: FAILED: $*" >&2; exit 1; }
cluster() { kubectl --context "$context" "$@"; }
gitops_values() {
  if [ -f "deploy/envs/$1/gitops.yaml" ]; then echo "deploy/envs/$1/gitops.yaml"; else echo deploy/envs/platform/gitops.yaml; fi
}
env_setting() { sed -n "s/^$2: *//p" "$(gitops_values "$1")"; }
env_namespace() {
  if [ -f "deploy/envs/$1/gitops.yaml" ]; then env_setting "$1" namespace; else echo "$1"; fi
}
chart_revision() { sed -n 's/^chartRevision: *//p' "$environments/$1/$1/charts.yaml"; }
. scripts/cluster/k8s-lib.sh

require_context() {
  [ -n "$context" ] ||
    fail "set K8S_CONTEXT to the kubeconfig context of the cluster, kubectl config get-contexts lists them. This never falls back to the current context"
}

require_inputs() {
  require_context
  case "$app_env" in
    dev|prod) ;;
    *) fail "set K8S_ENVIRONMENT to dev or prod for this cluster" ;;
  esac
  [ -n "${K8S_ENV_REPO:-}" ] && [ -n "${K8S_ENV_REPO_KEY:-}" ] ||
    fail "set K8S_ENV_REPO, the environment repository, and K8S_ENV_REPO_KEY, the path of its read-only deploy key"
  [ -f "$K8S_ENV_REPO_KEY" ] && [ -r "$K8S_ENV_REPO_KEY" ] || fail "K8S_ENV_REPO_KEY is $K8S_ENV_REPO_KEY, which is no readable file"
  [ -z "${K8S_SECRETS:-}" ] || { [ -f "$K8S_SECRETS" ] && [ -r "$K8S_SECRETS" ]; } ||
    fail "K8S_SECRETS is $K8S_SECRETS, which is no readable file"
}

stores_secrets() { [ -d "$environments/$1/$1/secrets" ]; }

from_a_file() {
  local env
  for env in "${envs[@]}"; do
    stores_secrets "$env" || printf '%s ' "$env"
  done
}

require_secrets() {
  local needing
  needing=$(from_a_file)
  [ -z "$needing" ] || [ -n "${K8S_SECRETS:-}" ] ||
    fail "set K8S_SECRETS to the file of secret values of this cluster, with the keys of infra/docker/.env.example: ${needing}has no secrets directory in $K8S_ENV_REPO, so its Secret comes from that file"
}

read_repository() {
  local env clone branch
  mkdir -p "$environments"
  for env in "${envs[@]}"; do
    clone=$environments/$env
    branch=$(env_setting "$env" environmentRevision)
    rm -rf "$clone"
    environment_git clone --quiet --depth 1 --branch "$branch" "$K8S_ENV_REPO" "$clone" ||
      fail "could not clone $branch of $K8S_ENV_REPO with the key in K8S_ENV_REPO_KEY"
    holds_values "$clone/$env" || fail "$K8S_ENV_REPO holds no values for $env"
    if [ "$env" = platform ] && grep -rq scrapeNamespaces "$clone/platform"; then
      fail "remove scrapeNamespaces from the platform values and pin charts that use the cluster environment"
    fi
    require_released_environment "$clone" "$env" "$(env_setting "$env" chartRepoURL)"
    python3 scripts/cluster/cluster_inventory.py expected "$clone" "$env" "$(chart_revision "$env")" \
      "$(env_setting "$env" chartRepoURL)" "$K8S_ENV_REPO" "$branch" >"$state/$env-expected.json"
    if [ "$env" = platform ]; then
      git show "$(chart_revision platform):deploy/charts/dependency/values.schema.json" |
        python3 -c 'import json, sys
schema = json.load(sys.stdin)["properties"]
sys.exit(sys.argv[1] not in schema.get("clusterEnvironment", {}).get("enum", []))' "$app_env" ||
        fail "fetch the pinned platform chart and verify it supports clusterEnvironment for $app_env"
    fi
    log "$env reads $K8S_ENV_REPO at $(git -C "$clone" rev-parse --short=12 HEAD) and the charts at $(chart_revision "$env" | cut -c1-12)"
  done
}

check_branch() {
  local tip
  tip=$(environment_git ls-remote --exit-code --heads "$K8S_ENV_REPO" "refs/heads/$branch" | cut -f1)
  [ "$tip" = "$revision" ] || fail "the environment branch changed, stop and review the handover"
}

helm_template() {
  docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$root:/repo:ro" -w /repo "$helm_image" template "$@"
}

render_application_sets() {
  local env
  local -a options
  for env in "${envs[@]}"; do
    options=(gitops deploy/charts/gitops --namespace "$(env_namespace "$env")" -f "$(gitops_values "$env")"
      --set-string "environment=$env" --set-string "namespace=$(env_namespace "$env")"
      --set-string "environmentRepoURL=$K8S_ENV_REPO" --set "pollSeconds=$poll_seconds")
    if [ "$env" = platform ]; then options+=(--set-string "clusterEnvironment=$app_env"); fi
    helm_template "${options[@]}" >"$state/$env.yaml"
    options+=(--set-string "environmentRevision=$revision")
    helm_template "${options[@]}" --show-only templates/appproject.yaml >"$state/$env-project.yaml"
    helm_template "${options[@]}" --show-only templates/applicationset.yaml --set policyOnly=true >"$state/$env-policy.yaml"

    options=(pods deploy/charts/admission-policy --namespace "$(env_namespace "$env")")
    helm_template "${options[@]}" --set-json 'validationActions=["Deny","Audit"]' --set-json 'unpinnedImages=[]' >"$state/$env-native.yaml"
    helm_template "${options[@]}" -f "$state/environments/$env/$env/admission-policy.yaml" \
      -f "$state/environments/$env/$env/admission-policy/pods.yaml" >"$state/$env-proposed.yaml"
    cmp -s "$state/$env-native.yaml" "$state/$env-proposed.yaml" ||
      fail "$env must enforce the native Pod rules with Deny and Audit and no image exceptions"
  done
}

default_storage_class() {
  cluster get storageclass \
    --output 'jsonpath={range .items[?(@.metadata.annotations.storageclass\.kubernetes\.io/is-default-class=="true")]}{.metadata.name}{"\n"}{end}'
}

check_storage_class() {
  local found
  needs_ebs=false
  found=$(default_storage_class)
  if [ -n "$found" ]; then
    log "the default storage class is $(tr '\n' ' ' <<<"$found")"
  elif cluster get csidriver ebs.csi.aws.com >/dev/null 2>&1; then
    needs_ebs=true
  else
    fail "the cluster has no default storage class and no driver ebs.csi.aws.com, create a default storage class before the charts ask for a volume"
  fi
}

check_secret_ownership() {
  local env namespace existing
  for env in "${envs[@]}"; do
    stores_secrets "$env" && continue
    namespace=$(env_namespace "$env")
    existing=$(cluster get crd applications.argoproj.io --ignore-not-found -o name)
    if [ -n "$existing" ]; then
      existing=$(argocd get applications.argoproj.io "$env-jaypay" --ignore-not-found -o name)
      [ -z "$existing" ] || fail "retire the $env-jaypay Application before restoring a Secret from a file"
    fi
    existing=$(cluster get crd externalsecrets.external-secrets.io --ignore-not-found -o name)
    if [ -n "$existing" ]; then
      existing=$(cluster --namespace "$namespace" get externalsecrets.external-secrets.io jaypay --ignore-not-found -o name)
      [ -z "$existing" ] || fail "the ExternalSecret in $namespace still manages jaypay"
    fi
    existing=$(cluster --namespace "$namespace" get secret jaypay --ignore-not-found -o 'jsonpath={.metadata.ownerReferences[*].kind}{.metadata.deletionTimestamp}')
    [ -z "$existing" ] || fail "the jaypay Secret in $namespace still has an owner or is being deleted"
  done
}

namespaces_and_secrets() {
  local env namespace
  for env in "${envs[@]}"; do
    namespace=$(env_namespace "$env")
    if [ "$env" = platform ]; then
      checks_provenance "$namespace" warn
    else
      cluster create namespace "$namespace" --dry-run=client --output yaml | cluster apply --server-side --filename - >/dev/null
      checks_provenance "$namespace" deny
    fi
    stores_secrets "$env" && continue
    cluster --namespace "$namespace" create secret generic jaypay --from-env-file="$K8S_SECRETS" --dry-run=client --output yaml |
      cluster --namespace "$namespace" apply --server-side --filename - >/dev/null
  done
}

operator() { cluster --namespace external-secrets "$@"; }

install_operator() {
  cluster apply --server-side --force-conflicts --filename "$operator_install" >/dev/null
}

secrets_operator() {
  [ "$(from_a_file | wc -w)" -lt ${#envs[@]} ] || return 0
  log "installing External Secrets Operator"
  with_retries install_operator
  operator wait --for=condition=Available deployment/external-secrets deployment/external-secrets-webhook \
    deployment/external-secrets-cert-controller --timeout=600s >/dev/null
  log "External Secrets Operator ready"
}

converged() {
  argocd get applications --selector app.kubernetes.io/part-of=jaypay --output json |
    python3 scripts/cluster/cluster_inventory.py converged "$state" "${envs[@]}" >"$state/last"
}

stage_ready() {
  argocd get applications --selector app.kubernetes.io/part-of=jaypay --output json |
    python3 scripts/cluster/cluster_inventory.py stage "$state" "${stages[@]}" >"$state/last"
}

policies_ready() {
  local env
  for env in "${envs[@]}"; do
    python3 scripts/cluster/native_gate.py "$context" "$(env_namespace "$env")" >"$state/last" 2>&1 || return 1
  done
}

advance_set() {
  local env=$1 target=$2
  argocd get applicationsets.argoproj.io "$env" --ignore-not-found -o json |
    python3 scripts/cluster/set_stage.py "$env" "$K8S_ENV_REPO" "$revision" "$branch" "$target" >"$state/$env-$target.json"
  check_branch
  argocd patch applicationsets.argoproj.io "$env" --type=json --patch-file "$state/$env-$target.json" >/dev/null
}

start_applications() {
  local env current i
  local -a stages
  for env in "${envs[@]}"; do
    current=$(argocd get applicationsets.argoproj.io "$env" --ignore-not-found -o json |
      python3 scripts/cluster/set_stage.py "$env" "$K8S_ENV_REPO" "$revision" "$branch")
    if [ "$current" = missing ]; then
      check_branch
      cluster apply --server-side --filename "$state/$env-project.yaml" >/dev/null
      cluster create --field-manager=kubectl --filename "$state/$env-policy.yaml" >/dev/null
      current=policy
    fi
    stages+=("$env=$current")
  done
  until_true "the policy Applications and existing inventory are ready" stage_ready
  until_true "native Pod rules protect both namespaces" policies_ready
  for i in "${!envs[@]}"; do
    env=${envs[$i]}
    [ "${stages[$i]}" = "$env=policy" ] || continue
    advance_set "$env" pinned
    stages[$i]="$env=pinned"
  done
  until_true "the full inventory is healthy before following $branch" stage_ready
  for i in "${!envs[@]}"; do
    env=${envs[$i]}
    if [ "${stages[$i]}" = "$env=pinned" ]; then
      advance_set "$env" tracking
    fi
    check_branch
    cluster apply --server-side --filename "$state/$env.yaml" >/dev/null
  done
  until_true "every application of ${envs[*]} runs what $K8S_ENV_REPO holds" converged
  check_branch
}

load_balancers() {
  cluster get services --all-namespaces \
    --output 'jsonpath={range .items[?(@.spec.type=="LoadBalancer")]}{.metadata.namespace}/{.metadata.name} {.status.loadBalancer.ingress[*].hostname}{.status.loadBalancer.ingress[*].ip}{"\n"}{end}'
}

hand_over() {
  local started=$SECONDS
  require_inputs
  mkdir -p "$state"
  [ -f "$argocd_install" ] && [ -f build/charts/envoy-gateway/local.yaml ] && [ -f "$operator_install" ] && [ -f "$kyverno_install" ] ||
    fail "the installs are not rendered, run make cluster-up"
  read_repository
  require_secrets
  local revision branch
  revision=$(git -C "$environments/platform" rev-parse HEAD)
  branch=$(env_setting platform environmentRevision)
  [ "$(env_setting "$app_env" environmentRevision)" = "$branch" ] &&
    [ "$(git -C "$environments/$app_env" rev-parse HEAD)" = "$revision" ] ||
    fail "both environments must use the same branch and commit"
  check_branch
  cluster get namespace kube-system >/dev/null || fail "the context $context reaches no cluster"
  check_environment
  check_secret_ownership
  render_application_sets
  render_gateway
  check_storage_class
  bind_platform
  python3 scripts/cluster/enforcement.py "$root" "$context"
  if [ "$needs_ebs" = true ]; then
    cluster apply --server-side --filename deploy/cluster/ebs-storage-class.yaml >/dev/null
    log "created the default storage class gp3 for ebs.csi.aws.com"
  fi
  log "installing Kyverno"
  with_retries install_kyverno
  wait_for_kyverno
  wait_for_image_policies
  log "Kyverno ready after $((SECONDS - started))s"
  namespaces_and_secrets
  log "installing Argo CD on $context"
  with_retries install_argocd
  connect_repository
  log "installing Envoy Gateway"
  with_retries install_envoy_gateway
  wait_for_argocd
  log "Argo CD ready after $((SECONDS - started))s"
  wait_for_envoy_gateway
  log "Envoy Gateway ready after $((SECONDS - started))s"
  secrets_operator
  start_applications
  log "$(cat "$state/last") after $((SECONDS - started))s"
  report_restarts
  load_balancers | sed 's/^/cluster: load balancer /'
}

remove_kyverno() {
  cluster delete imagevalidatingpolicy --all --ignore-not-found >/dev/null 2>&1 || true
  cluster --namespace kyverno delete deployment kyverno-admission-controller --ignore-not-found --cascade=foreground --wait >/dev/null
  cluster delete validatingwebhookconfiguration,mutatingwebhookconfiguration --selector webhook.kyverno.io/managed-by=kyverno --ignore-not-found >/dev/null
  cluster delete namespace kyverno --ignore-not-found --wait >/dev/null
}

up() {
  require_inputs
  scripts/verify/verify.sh charts
  hand_over
}

nothing_left_outside() {
  local left
  left=$({ load_balancers | sed 's/^/the load balancer of /'; cluster get persistentvolumes --output name; } | tr '\n' ' ')
  echo "${left:-nothing}" >"$state/last"
  [ -z "$left" ]
}

down() {
  local sets env
  require_context
  [ "${K8S_CONFIRM:-}" = "down $context" ] ||
    fail "this deletes every workload, load balancer and volume of $context. Set K8S_CONFIRM=\"down $context\" to do it"
  mkdir -p "$state"
  sets=$(argocd get applicationsets --selector app.kubernetes.io/part-of=jaypay --ignore-not-found \
    --output 'jsonpath={range .items[*]}{.metadata.name}{"\n"}{end}' 2>/dev/null || true)
  argocd delete applicationsets --selector app.kubernetes.io/part-of=jaypay --ignore-not-found --wait >/dev/null 2>&1 || true
  argocd delete applications --selector app.kubernetes.io/part-of=jaypay --ignore-not-found --wait >/dev/null 2>&1 || true
  for env in $sets; do
    log "deleting the namespace $(env_namespace "$env")"
    cluster delete namespace "$(env_namespace "$env")" --ignore-not-found --wait >/dev/null
  done
  until_true "the load balancers and the volumes of $context are gone" nothing_left_outside
  cluster delete namespace external-secrets --ignore-not-found --wait >/dev/null
  remove_kyverno
  cluster delete namespace envoy-gateway-system --ignore-not-found --wait >/dev/null
  cluster delete namespace argocd --ignore-not-found --wait >/dev/null
  log "$context runs nothing of JayPay and holds no load balancer and no volume. It is safe to destroy"
}

case "${1:-}" in
  up|hand-over|down)
    mkdir -p "$state"
    exec 9>"$state/handover.lock"
    python3 -c 'import fcntl; fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)' || fail "cannot lock the cluster working directory"
    ;;
esac

case "${1:-}" in
  up) up ;;
  hand-over) hand_over ;;
  down) down ;;
  *) echo "usage: $0 up|hand-over|down" >&2; exit 2 ;;
esac
