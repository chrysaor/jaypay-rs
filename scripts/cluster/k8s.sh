#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
profile=jaypay
context=kind-$profile
node=$profile-control-plane
env_dir=deploy/envs/local
setting() { sed -n "s/^$1: *//p" "$env_dir/gitops.yaml"; }
namespace=$(setting namespace)
revision=$(setting revision)
repo_path=$(setting repoURL)
repo_path=${repo_path#file://}
app_env=local
other_env=dev
if [ -n "${K8S_ENV_REPO:-}" ]; then
  app_env=dev
  other_env=local
fi
envs=(platform "$app_env")
inactive=("$other_env" staging prod)
env_setting() { sed -n "s/^$2: *//p" "deploy/envs/$1/gitops.yaml"; }
env_namespace() { env_setting "$1" namespace; }
platform_namespace=$(env_namespace platform)
kubernetes_version=v1.36.4
open_files=1048576
cluster_disk_gib=12
timeout=${K8S_TIMEOUT:-1200}
host_git=$root/build/k8s/git
mirror=$host_git/$(basename "$repo_path")
environments=$root/build/k8s/environments
helm_image=$(sed -n 's/^HELM_IMAGE=//p' scripts/verify/verify.sh)
mkdir -p build/k8s
export KUBECONFIG=$root/build/k8s/kubeconfig
export GIT_AUTHOR_NAME="make k8s-up" GIT_AUTHOR_EMAIL=k8s-up@jaypay.localhost
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL

log() { echo "k8s: $*"; }
fail() { echo "k8s: FAILED: $*" >&2; exit 1; }
cluster() { kubectl --context "$context" "$@"; }
kube() { cluster --namespace "$namespace" "$@"; }
mirror_git() { git --git-dir "$mirror" "$@"; }
in_node() { docker exec --interactive "$node" "$@"; }
loaded_image() { in_node cat "/var/lib/jaypay-images/$1" 2>/dev/null </dev/null || true; }
changed_images=()
changed_ids=()
published=""
repository_envs=()

state=build/k8s
argocd_install=build/charts/argocd/local.yaml
kyverno_install=build/charts/kyverno-local/kyverno.yaml
. scripts/cluster/k8s-lib.sh

rendered_containers() {
  local images=(build/charts/platform)
  is_repository_env "$app_env" || images+=("build/charts/$app_env")
  python3 - "$1" "${images[@]}" <<'PY'
import json, sys
for path in sys.argv[2:]:
    for line in open(f"{path}.json"):
        manifest = json.loads(line)
        if manifest["kind"] == sys.argv[1]:
            container = manifest["spec"]["template"]["spec"]["containers"][0]
            print(manifest["metadata"]["name"], container["image"], container.get("imagePullPolicy", ""))
PY
}

rendered_migrations() {
  python3 - "$2" "build/charts/$1.json" <<'PY2'
import json, sys
for line in open(sys.argv[2]):
    manifest = json.loads(line)
    labels = manifest["metadata"].get("labels", {})
    if manifest["kind"] == "Job" and labels.get("app.kubernetes.io/component") == "migration" and labels.get("app.kubernetes.io/name") == sys.argv[1]:
        print(manifest["metadata"]["name"])
PY2
}

migrations_completed() {
  local namespace=$1 job
  shift
  for job in "$@"; do
    cluster --namespace "$namespace" wait --for=condition=complete "job/$job" --timeout=5s >"$state/last" 2>&1 || return 1
  done
}

run_migrations_again() {
  local env=$1 name=$2 namespace jobs
  namespace=$(env_namespace "$env")
  jobs=$(rendered_migrations "$env" "$name")
  [ -n "$jobs" ] || return 0
  cluster --namespace "$namespace" delete job $jobs --ignore-not-found >/dev/null || fail "could not delete the migration Jobs of $name in $env"
  until_true "Argo CD ran the migration of $name again in $env" migrations_completed "$namespace" $jobs
}

stop_tree() {
  local child
  for child in $(pgrep -P "$1"); do
    stop_tree "$child"
  done
  kill "$1" 2>/dev/null || true
}

stop_pulls() {
  local pid
  for pid in $(jobs -p); do
    stop_tree "$pid"
  done
}

pull_images() {
  local name image policy
  while read -r name image policy; do
    (
      started=$SECONDS
      if in_node crictl pull "$image" >/dev/null 2>&1 </dev/null; then
        log "the node has the $name image after $((SECONDS - started))s"
      else
        log "the node could not pull $image, the kubelet will retry"
      fi
    ) &
  done < <({ rendered_containers StatefulSet; rendered_containers DaemonSet; rendered_containers Job; rendered_containers Deployment; } | awk '$3 != "Never"' | sort -u -k2,2)
}

load_images() {
  local name image policy built sources=() targets=() names=() ids=()
  while read -r name image policy; do
    [ "$policy" = Never ] || continue
    built=$(docker image inspect --format '{{.Id}}' "jaypay/$name" 2>/dev/null) || fail "jaypay/$name is missing, run make images"
    [ "$(loaded_image "$name")" = "$built" ] && continue
    sources+=("jaypay/$name")
    targets+=("$image")
    names+=("$name")
    ids+=("$built")
  done < <(rendered_containers Deployment; rendered_containers StatefulSet)
  [ ${#sources[@]} -gt 0 ] || { log "the node already has every working tree image"; return; }
  log "loading ${#sources[@]} working tree image(s) into the node"
  docker save "${sources[@]}" | in_node ctr --namespace k8s.io images import - >/dev/null
  for index in "${!sources[@]}"; do
    in_node rm -f "/var/lib/jaypay-images/${names[$index]}" </dev/null
    in_node ctr --namespace k8s.io images tag --force "docker.io/${sources[$index]}:latest" "${targets[$index]}" >/dev/null </dev/null
  done
  changed_images=("${names[@]}")
  changed_ids=("${ids[@]}")
}

record_loaded_images() {
  local index
  in_node mkdir -p /var/lib/jaypay-images </dev/null
  for index in ${changed_images[@]+"${!changed_images[@]}"}; do
    in_node tee "/var/lib/jaypay-images/${changed_images[$index]}" <<<"${changed_ids[$index]}" >/dev/null
  done
}

require_docker_disk() {
  local free
  free=$(docker run --rm --entrypoint df "kindest/node:$kubernetes_version" --output=avail --block-size=1G / | tail -n 1 | tr -d ' ')
  [[ "$free" =~ ^[0-9]+$ ]] || fail "could not measure the disk Docker has left: $free"
  [ "$free" -ge "$cluster_disk_gib" ] ||
    fail "Docker has $free GiB of disk left and the cluster needs $cluster_disk_gib, free some, for example with docker image prune"
}

check_mount() {
  local mounts
  mounts=$(docker inspect --format '{{range .Mounts}}{{.Source}}:{{.Destination}}{{println}}{{end}}' "$node")
  grep -Fxq "$host_git:$(dirname "$repo_path")" <<<"$mounts" ||
    fail "the running cluster $profile does not mount $host_git, use its owning worktree"
}

start_cluster() {
  mkdir -p "$host_git"
  if [ "$(docker inspect --format '{{.State.Running}}' "$node" 2>/dev/null)" = true ]; then
    check_mount
    log "the kind cluster $profile is already running"
    kind export kubeconfig --name "$profile" >/dev/null 2>&1
  else
    require_docker_disk
    kind create cluster --name "$profile" --image "kindest/node:$kubernetes_version" --wait 300s --config - <<EOF
kind: Cluster
apiVersion: kind.x-k8s.io/v1alpha4
nodes:
  - role: control-plane
    extraMounts:
      - hostPath: $host_git
        containerPath: $(dirname "$repo_path")
        readOnly: true
EOF
    in_node sh -c "mkdir -p /etc/systemd/system/containerd.service.d && printf '[Service]\nLimitNOFILE=$open_files\n' >/etc/systemd/system/containerd.service.d/open-files.conf && systemctl daemon-reload && systemctl restart containerd" </dev/null
    until_true "the node is ready after the restart of containerd" cluster wait --for=condition=Ready node --all --timeout=5s
  fi
}

publish_working_tree() {
  local objects index tree parent commit
  [ -d "$mirror" ] || git init --quiet --bare --initial-branch "$revision" "$mirror"
  objects=$(git rev-parse --path-format=absolute --git-path objects)
  index=$(mktemp "$root/build/k8s/index.XXXXXX")
  parent=$(mirror_git rev-parse --verify --quiet "refs/heads/$revision^{commit}" || true)
  tree=$(
    export GIT_INDEX_FILE=$index GIT_OBJECT_DIRECTORY=$mirror/objects GIT_ALTERNATE_OBJECT_DIRECTORIES=$objects
    git read-tree HEAD && git add --all && git write-tree
  )
  rm -f "$index"
  if [ -n "$parent" ] && [ "$(mirror_git rev-parse "$parent^{tree}")" = "$tree" ]; then
    published=$parent
    log "$revision in $mirror is already the working tree, ${published:0:12}"
    return
  fi
  published=$(GIT_ALTERNATE_OBJECT_DIRECTORIES=$objects mirror_git commit-tree "$tree" ${parent:+-p "$parent"} \
    -m "Working tree on top of $(git rev-parse --short HEAD)")
  mirror_git update-ref "refs/heads/$revision" "$published" ${parent:+"$parent"}
  GIT_ALTERNATE_OBJECT_DIRECTORIES=$objects mirror_git repack -a -d -q
  log "published the working tree to $revision in $mirror as ${published:0:12}"
}

is_repository_env() { [[ " ${repository_envs[*]-} " == *" $1 "* ]]; }
chart_revision() { sed -n 's/^chartRevision: *//p' "$environments/$1/$1/charts.yaml"; }

env_files() {
  local dir=deploy/envs/$1
  is_repository_env "$1" && dir=$environments/$1/$1
  find "$dir" -mindepth 2 -maxdepth 2 -path "$dir/${2:-*}/*.yaml" | wc -l | tr -d ' '
}

env_revision() {
  if is_repository_env "$1"; then
    echo "$(chart_revision "$1") $(git -C "$environments/$1" rev-parse HEAD)"
  else
    echo "$published"
  fi
}

converged() {
  local component=$1 listing env expected=0 ready=0 total=0
  shift
  listing=$(applications "$component")
  for env in "$@"; do
    expected=$((expected + $(env_files "$env" "$component")))
    ready=$((ready + $(grep -c "^$env-[^ ]* $(env_revision "$env") Synced Healthy$" <<<"$listing" || true)))
    total=$((total + $(grep -c "^$env-" <<<"$listing" || true)))
  done
  echo "$ready of $expected ${component:-applications} of $* synced and healthy, $total generated" >"$state/last"
  [ "$total" -eq "$expected" ] && [ "$ready" -eq "$expected" ]
}

validate_repository_settings() {
  [ -n "${K8S_ENV_REPO:-}${K8S_ENV_REPO_KEY:-}" ] || return 0
  [ -n "${K8S_ENV_REPO:-}" ] && [ -n "${K8S_ENV_REPO_KEY:-}" ] ||
    fail "set both K8S_ENV_REPO, the environment repository, and K8S_ENV_REPO_KEY, the path of its read-only deploy key, or neither"
  [ -f "$K8S_ENV_REPO_KEY" ] && [ -r "$K8S_ENV_REPO_KEY" ] || fail "K8S_ENV_REPO_KEY is $K8S_ENV_REPO_KEY, which is no readable file"
}

read_environment_repository() {
  local env=$app_env clone branch
  repository_envs=()
  [ "$app_env" = dev ] || return 0
  clone=$environments/$env
  branch=$(env_setting "$env" environmentRevision)
  rm -rf "$clone"
  environment_git clone --quiet --depth 1 --branch "$branch" "$K8S_ENV_REPO" "$clone" ||
    fail "could not clone $branch of $K8S_ENV_REPO with the key in K8S_ENV_REPO_KEY"
  holds_values "$clone/$env" || fail "$K8S_ENV_REPO holds no values for $env"
  require_released_environment "$clone" "$env" "$(env_setting "$env" chartRepoURL)"
  repository_envs+=("$env")
  log "$env reads $K8S_ENV_REPO at $(git -C "$clone" rev-parse --short=12 HEAD) and the charts at $(chart_revision "$env" | cut -c1-12)"
}

render_repository_gitops() {
  local env
  for env in ${repository_envs[@]+"${repository_envs[@]}"}; do
    docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$root:/repo" -w /repo "$helm_image" \
      template gitops deploy/charts/gitops --namespace "$(env_namespace "$env")" -f "deploy/envs/$env/gitops.yaml" \
      --set-string "environmentRepoURL=$K8S_ENV_REPO" >"$state/$env-gitops.yaml"
  done
}

connect_environment_repository() {
  if [ ${#repository_envs[@]} -eq 0 ]; then
    argocd delete secret environment-repository --ignore-not-found >/dev/null
    return
  fi
  connect_repository
}

gateway_service() {
  cluster --namespace envoy-gateway-system get service --output name \
    --selector "gateway.envoyproxy.io/owning-gateway-namespace=$namespace,gateway.envoyproxy.io/owning-gateway-name=gateway"
}

up() {
  local started=$SECONDS deployed name env kind manifest
  scripts/verify/verify.sh charts
  read_environment_repository
  render_repository_gitops
  start_cluster
  check_environment
  for env in "${envs[@]}"; do
    cluster create namespace "$(env_namespace "$env")" --dry-run=client --output yaml | cluster apply --server-side --filename - >/dev/null
    cluster --namespace "$(env_namespace "$env")" create secret generic jaypay --from-env-file=infra/docker/.env --dry-run=client --output yaml |
      cluster --namespace "$(env_namespace "$env")" apply --server-side --filename - >/dev/null
    checks_provenance "$(env_namespace "$env")" warn
  done
  log "installing Argo CD"
  with_retries install_argocd
  connect_environment_repository
  log "installing Envoy Gateway"
  with_retries install_envoy_gateway
  log "installing Kyverno"
  with_retries install_kyverno
  trap stop_pulls EXIT
  pull_images
  publish_working_tree
  deployed=$(for env in "${envs[@]}"; do cluster --namespace "$(env_namespace "$env")" get deployment,statefulset --output name | sed "s|^|$(env_namespace "$env")/|"; done)
  load_images
  wait_for_argocd
  log "Argo CD ready after $((SECONDS - started))s"
  wait_for_envoy_gateway
  log "Envoy Gateway ready after $((SECONDS - started))s"
  wait_for_kyverno
  wait_for_image_policies
  log "Kyverno ready after $((SECONDS - started))s"
  for env in "${envs[@]}"; do
    manifest=build/charts/$env/gitops.yaml
    if is_repository_env "$env"; then
      manifest=$state/$env-gitops.yaml
    fi
    cluster apply --server-side --filename "$manifest" >/dev/null
  done
  for name in ${changed_images[@]+"${changed_images[@]}"}; do
    for env in "${envs[@]}"; do
      is_repository_env "$env" && continue
      run_migrations_again "$env" "$name"
      for kind in deployment statefulset; do
        if grep -qx "$(env_namespace "$env")/$kind.apps/$name" <<<"$deployed"; then
          cluster --namespace "$(env_namespace "$env")" rollout restart "$kind" "$name"
        fi
      done
    done
  done
  record_loaded_images
  until_true "the dependencies are synced and healthy" converged dependency "${envs[@]}"
  log "dependencies ready after $((SECONDS - started))s"
  until_true "every application is synced and healthy" converged "" "${envs[@]}"
  wait
  until_true "the gateway accepted every policy" policies_accepted
  log "$(cat "$state/last") after $((SECONDS - started))s, the local mirror at ${published:0:12}"
  report_restarts
  log "KUBECONFIG=$KUBECONFIG kubectl --namespace $(env_namespace "$app_env") get pods"
}

check_environment() {
  local existing crd resource
  existing=$(cluster get namespace "${inactive[@]}" --ignore-not-found -o name)
  [ -z "$existing" ] || fail "cannot run $app_env alongside $existing, preserve any data before recreating the kind cluster"
  for resource in applicationsets appprojects applications; do
    crd=$(cluster get crd "$resource.argoproj.io" --ignore-not-found -o name)
    [ -n "$crd" ] || continue
    if [ "$resource" = applications ]; then
      existing=$(argocd get applications.argoproj.io -o 'custom-columns=PROJECT:.spec.project,DESTINATION:.spec.destination.namespace' --no-headers)
      existing=$(awk -v other="$other_env" '$1 == other || $2 == other || $1 == "prod" || $2 == "prod" || $1 == "staging" || $2 == "staging"' <<<"$existing")
    else
      existing=$(argocd get "$resource.argoproj.io" "${inactive[@]}" --ignore-not-found -o name)
    fi
    [ -z "$existing" ] || fail "cannot run $app_env alongside $existing"
  done
}

policies_accepted() {
  cluster get envoyextensionpolicy,securitypolicy,backendtrafficpolicy,clienttrafficpolicy --all-namespaces --output json |
    python3 "$root/scripts/cluster/gateway_policies.py" >"$state/refused-policies" && return 0
  head -c 600 "$state/refused-policies" >"$state/last"
  return 1
}

forwards=()
scaled_file=""
scaled_original=""
forwarded_port=""

stop_forwards() {
  [ ${#forwards[@]} -eq 0 ] || kill "${forwards[@]}" 2>/dev/null || true
}

forward() {
  local name=$1 target_namespace=$2 target=$3 ports=$4 output=build/k8s/port-forward-$1.log
  kubectl --context "$context" --namespace "$target_namespace" port-forward "$target" "$ports" 9>&- >"$output" 2>&1 &
  forwards+=($!)
  for _ in $(seq 1 30); do
    forwarded_port=$(sed -n 's/^Forwarding from 127\.0\.0\.1:\([0-9]*\) .*/\1/p' "$output" | head -1)
    [ -z "$forwarded_port" ] || return 0
    kill -0 "${forwards[${#forwards[@]} - 1]}" 2>/dev/null || fail "port-forward to $name stopped: $(cat "$output")"
    sleep 1
  done
  fail "port-forward to $name did not start: $(cat "$output")"
}

smoke() {
  local env=$app_env
  [ "${K8S_SMOKE_ENVS:-$env}" = "$env" ] || fail "K8S_SMOKE_ENVS must match $env"
  read_environment_repository
  check_environment
  log "smoke test of $env"
  if is_repository_env "$env"; then
    until_true "$env runs what $K8S_ENV_REPO holds" converged "" "$env"
    log "$(cat "$state/last") at $(env_revision "$env"), images: $(cluster --namespace "$(env_namespace "$env")" get deployments \
      --output jsonpath='{range .items[*]}{.spec.template.spec.containers[0].image}{"\n"}{end}' | sort -u | tr '\n' ' ')"
  fi
  (namespace=$(env_namespace "$env"); smoke_environment)
  admission_check
  report_restarts
}

smoke_environment() {
  local web_port admin_port partner_port settlement_port shop_port developers_port clickhouse prometheus banking money wallet grafana vault tokens
  web_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="web")].port}')
  admin_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="admin")].port}')
  partner_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="partner")].port}')
  settlement_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="settlement")].port}')
  shop_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="shop")].port}')
  developers_port=$(kube get gateway gateway --output jsonpath='{.spec.listeners[?(@.name=="developers")].port}')
  trap stop_forwards EXIT
  forward clickhouse "$platform_namespace" service/clickhouse :8123
  clickhouse=$forwarded_port
  forward prometheus "$platform_namespace" service/prometheus :9090
  prometheus=$forwarded_port
  forward banking-service "$namespace" service/banking-service :8080
  banking=$forwarded_port
  forward keycloak "$namespace" service/keycloak 8092:8080
  forward money-service "$namespace" service/money-service :8080
  money=$forwarded_port
  forward wallet-service "$namespace" service/wallet-service :8080
  wallet=$forwarded_port
  forward grafana "$platform_namespace" service/grafana :3000
  grafana=$forwarded_port
  forward vault "$namespace" service/vault :8200
  vault=$forwarded_port
  forward gateway envoy-gateway-system "$(gateway_service)" "$admin_port:$admin_port"
  forward gateway-web envoy-gateway-system "$(gateway_service)" "$web_port:$web_port"
  forward gateway-partner envoy-gateway-system "$(gateway_service)" "$partner_port:$partner_port"
  forward gateway-settlement envoy-gateway-system "$(gateway_service)" "$settlement_port:$settlement_port"
  [ -z "$shop_port" ] || forward gateway-shop envoy-gateway-system "$(gateway_service)" "$shop_port:$shop_port"
  forward gateway-developers envoy-gateway-system "$(gateway_service)" "$developers_port:$developers_port"
  until_true "the gateway answers through the port-forward" curl -s -o /dev/null "http://localhost:$admin_port/"
  until_true "the partner site answers through the port-forward" curl -s -o /dev/null "http://localhost:$partner_port/"
  until_true "the settlement site answers through the port-forward" curl -s -o /dev/null "http://localhost:$settlement_port/"
  [ -z "$shop_port" ] || until_true "the shop site answers through the port-forward" curl -s -o /dev/null "http://localhost:$shop_port/"
  until_true "the developer site answers through the port-forward" curl -s -o /dev/null "http://localhost:$developers_port/"
  until_true "the gateway answers for the customer site" curl -s -o /dev/null "http://localhost:$web_port/"
  service_tokens
  SMOKE_STACK=kubernetes SMOKE_CONTEXT=$context SMOKE_NAMESPACE=$namespace SMOKE_NAMESPACES="$platform_namespace $namespace" SMOKE_WEB_URL="http://localhost:$web_port" SMOKE_ADMIN_URL="http://localhost:$admin_port" SMOKE_PARTNER_URL="http://localhost:$partner_port" SMOKE_SETTLEMENT_URL="http://localhost:$settlement_port" SMOKE_SHOP_URL="${shop_port:+http://localhost:$shop_port}" SMOKE_DEVELOPERS_URL="http://localhost:$developers_port" \
    SMOKE_CLICKHOUSE_URL="http://127.0.0.1:$clickhouse" SMOKE_PROMETHEUS_URL="http://127.0.0.1:$prometheus" \
    SMOKE_BANKING_URL="http://127.0.0.1:$banking" SMOKE_KEYCLOAK_URL=http://localhost:8092 SMOKE_MONEY_URL="http://127.0.0.1:$money" SMOKE_WALLET_URL="http://127.0.0.1:$wallet" \
    SMOKE_GRAFANA_URL="http://127.0.0.1:$grafana" SMOKE_VAULT_URL="http://127.0.0.1:$vault" \
    SMOKE_SERVICE_URLS="http://127.0.0.1:$banking http://127.0.0.1:$money" \
    SMOKE_SERVICE_NAME=gateway SMOKE_BANKING_TOKEN_FILE="$tokens/gateway-banking-service" SMOKE_MONEY_TOKEN_FILE="$tokens/gateway-money-service" SMOKE_WALLET_TOKEN_FILE="$tokens/gateway-wallet-service" scripts/stack/smoke.sh
  callers_are_proven
}

gateway_account() {
  cluster --namespace envoy-gateway-system get serviceaccounts --output name |
    sed -n "s|^serviceaccount/\(envoy-$namespace-gateway-[a-z0-9]*\)$|\1|p" | head -n 1
}

service_token() {
  local account_namespace=$1 account=$2 audience=$3 file=$4
  (umask 077 && cluster --namespace "$account_namespace" create token "$account" --audience "$audience" --duration 20m >"$file") ||
    fail "kubectl did not make a token of $account_namespace/$account for $audience"
}

service_tokens() {
  local gateway
  gateway=$(gateway_account)
  [ -n "$gateway" ] || fail "no service account of the gateway proxies of $namespace in envoy-gateway-system"
  tokens=$(mktemp -d "$state/service-tokens.XXXXXX")
  service_token envoy-gateway-system "$gateway" banking-service "$tokens/gateway-banking-service"
  service_token envoy-gateway-system "$gateway" money-service "$tokens/gateway-money-service"
  service_token envoy-gateway-system "$gateway" wallet-service "$tokens/gateway-wallet-service"
  service_token "$namespace" payment-service banking-service "$tokens/payment-service-banking-service"
  service_token "$namespace" money-query-service banking-service "$tokens/money-query-service-banking-service"
}

refused_caller() {
  local what=$1 status=$2 error=$3 method=$4 url=$5 token_file=$6 name=$7 extra=${8:-} answered args
  args=(-sS -o "$state/refused-caller" -w '%{http_code}' --max-time 30 -X "$method" -H "Content-Type: application/json" --data '{"requestId":"k8s-smoke-refused"}')
  [ -z "$name" ] || args+=(-H "X-JayPay-Service: $name")
  [ -z "$extra" ] || args+=(-H "$extra")
  if [ -n "$token_file" ]; then
    printf 'X-JayPay-Service-Token: %s\n' "$(tr -d '\n' <"$token_file")" >"$tokens/header"
    args+=(-H @"$tokens/header")
  fi
  answered=$(curl "${args[@]}" "$url") || fail "$what: curl did not reach $url"
  [ "$answered" = "$status" ] && grep -q "\"error\":\"$error\"" "$state/refused-caller" ||
    fail "$what answered HTTP $answered $(head -c 300 "$state/refused-caller") instead of $status $error"
  log "$what is refused with $status $error"
}

callers_are_proven() {
  local banking_url=http://127.0.0.1:$banking
  refused_caller "a pod of payment-service that names remittance-service" 403 SERVICE_NAME_MISMATCH \
    POST "$banking_url/banking/firmbanking/inquire" "$tokens/payment-service-banking-service" remittance-service
  refused_caller "a call to banking-service without a token" 401 SERVICE_TOKEN_MISSING \
    POST "$banking_url/banking/firmbanking/inquire" "" payment-service
  refused_caller "a pod of money-query-service on a route of payment-service and remittance-service" 403 CALLER_NOT_ALLOWED \
    POST "$banking_url/banking/firmbanking/inquire" "$tokens/money-query-service-banking-service" money-query-service
  refused_caller "a pod of payment-service that names a staff member" 403 STAFF_HEADER_NOT_FROM_GATEWAY \
    POST "$banking_url/banking/firmbanking/inquire" "$tokens/payment-service-banking-service" payment-service "X-JayPay-Staff: k8s-smoke"
  rm -rf "$tokens"
}

commit_to_mirror() {
  local message=$1 path=$2 content=$3 parent index blob tree commit
  parent=$(mirror_git rev-parse "refs/heads/$revision")
  index=$(mktemp "$root/build/k8s/index.XXXXXX")
  blob=$(mirror_git hash-object -w --stdin <<<"$content")
  tree=$(
    export GIT_INDEX_FILE=$index
    mirror_git read-tree "$parent" && mirror_git update-index --cacheinfo "100644,$blob,$path" && mirror_git write-tree
  )
  rm -f "$index"
  commit=$(mirror_git commit-tree "$tree" -p "$parent" -m "$message")
  mirror_git update-ref "refs/heads/$revision" "$commit" "$parent"
  echo "$commit"
}

replicas_are() {
  local deployment=$1 want=$2 actual
  actual=$(kube get deployment "$deployment" --output jsonpath='{.spec.replicas} {.status.availableReplicas}')
  echo "$deployment has replicas ${actual% *}, ${actual#* } available" >"$state/last"
  [ "$actual" = "$want $want" ]
}

application_at() {
  local application=$1 commit=$2 status
  status=$(argocd get application "$application" --output jsonpath='{.status.sync.revision} {.status.sync.status}')
  echo "$application is at ${status:0:12}, ${status#* }" >"$state/last"
  [ "$status" = "$commit Synced" ]
}

restore_scaled_file() {
  [ -z "$scaled_file" ] || commit_to_mirror "Restore $scaled_file" "$scaled_file" "$scaled_original" >/dev/null
}

gitops_check() {
  local workload=frontend-web file original replicas scaled commit started
  [ "$app_env" = local ] || fail "the scale check needs local"
  check_environment
  file=$env_dir/frontend/$workload.yaml
  [ -d "$mirror" ] || fail "$mirror is missing, run make k8s-up first"
  original=$(mirror_git show "refs/heads/$revision:$file")
  replicas=$(sed -n 's/^replicas: *//p' <<<"$original")
  replicas=${replicas:-1}
  scaled=$((replicas + 1))
  until_true "$workload runs $replicas replicas" replicas_are "$workload" "$replicas"

  scaled_file=$file scaled_original=$original
  trap restore_scaled_file EXIT
  commit=$(commit_to_mirror "Scale $workload to $scaled replicas" "$file" "$(grep -v '^replicas:' <<<"$original")
replicas: $scaled")
  started=$SECONDS
  log "committed ${commit:0:12} to $revision, which sets $file to $scaled replicas"
  until_true "the commit reaches the cluster" replicas_are "$workload" "$scaled"
  until_true "local-$workload is synced to the commit" application_at "local-$workload" "$commit"
  log "PASSED: the commit reached the cluster in $((SECONDS - started))s, nothing was applied by hand"

  commit=$(commit_to_mirror "Scale $workload back to $replicas replicas" "$file" "$original")
  scaled_file=""
  until_true "the revert commit reaches the cluster" replicas_are "$workload" "$replicas"
  until_true "local-$workload is synced to the revert commit" application_at "local-$workload" "$commit"
  log "committed ${commit:0:12}, which restores $file, and the cluster followed"

  kube scale deployment "$workload" --replicas "$((replicas + 2))" >/dev/null
  started=$SECONDS
  log "scaled $workload to $((replicas + 2)) replicas by hand"
  until_true "Argo CD reverts the manual scale" replicas_are "$workload" "$replicas"
  log "PASSED: Argo CD reverted the manual scale in $((SECONDS - started))s"
}

policy_check() {
  local env
  check_environment
  for env in "${envs[@]}"; do
    [ -f "build/charts/$env.json" ] || fail "build/charts/$env.json is missing, run make k8s-up first"
    python3 scripts/cluster/policy-check.py "$root" "build/charts/$env.json" "$(env_namespace "$env")" "$context" "${inactive[@]}"
  done
}

admission_check() {
  local env
  for env in "${envs[@]}"; do
    if is_repository_env "$env" && [ "$(env_files "$env" admission-policy)" -eq 0 ]; then
      log "admission-check: $env reads an environment repository without admission-policy/, so it has no pod rules, skipped"
      continue
    fi
    python3 scripts/cluster/admission-check.py "$root" "$(env_namespace "$env")" "$context"
  done
  for env in "${envs[@]}"; do
    python3 scripts/cluster/attestation-check.py "$root" "$(env_namespace "$env")" "$context"
  done
  refusal_check
}

refusal_check() {
  local status=0
  cluster create namespace provenance-refusal --dry-run=client --output yaml | cluster apply --server-side --filename - >/dev/null
  checks_provenance provenance-refusal deny
  python3 scripts/cluster/attestation-check.py "$root" provenance-refusal "$context" || status=$?
  cluster delete namespace provenance-refusal --wait=false >/dev/null
  return "$status"
}

down() {
  local nodes
  nodes=$(docker ps --all --filter "name=^/$node$" --format '{{.Names}}')
  if [ "$nodes" = "$node" ]; then
    check_mount
    kind delete cluster --name "$profile"
  fi
  rm -rf "$KUBECONFIG" "$host_git"
}

case "${1:-}" in
  up|smoke|environment-repository|gitops-check|admission-check|policy-check|down)
    [ "$1" = down ] || validate_repository_settings
    mkdir -p "$HOME/.cache/jaypay"
    exec 9>"$HOME/.cache/jaypay/$profile.lock"
    python3 -c 'import fcntl; fcntl.flock(9, fcntl.LOCK_EX | fcntl.LOCK_NB)' || fail "cannot lock the kind cluster"
    ;;
esac

case "${1:-}" in
  up) up ;;
  smoke) smoke ;;
  restarts) report_restarts ;;
  gitops-check) gitops_check ;;
  policy-check) policy_check ;;
  admission-check) read_environment_repository; check_environment; admission_check ;;
  gateway-certificates) gateway_certificates ;;
  docker-disk) require_docker_disk ;;
  environment-repository) read_environment_repository; render_repository_gitops; check_environment; connect_environment_repository ;;
  down) down ;;
  *) echo "usage: $0 up|smoke|restarts|gitops-check|policy-check|admission-check|gateway-certificates|docker-disk|environment-repository|down" >&2; exit 2 ;;
esac
