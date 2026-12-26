until_true() {
  local what=$1 deadline=$((SECONDS + timeout)) next_report=$((SECONDS + 30))
  shift
  : >"$state/last"
  until "$@"; do
    [ "$SECONDS" -lt "$deadline" ] || fail "$what did not happen within ${timeout}s: $(cat "$state/last")"
    if [ "$SECONDS" -ge "$next_report" ]; then
      log "waiting until $what: $(cat "$state/last")"
      next_report=$((SECONDS + 30))
    fi
    sleep 2
  done
}

with_retries() {
  local attempt
  for attempt in 1 2 3 4 5; do
    "$@" && return
    log "attempt $attempt of: $* failed, retrying"
    sleep 10
  done
  fail "$* failed five times"
}

argocd() { cluster --namespace argocd "$@"; }

check_environment() {
  local existing crd resource env claims
  local columns='custom-columns=NAME:.metadata.name,ENV:.metadata.labels.jaypay\.io/environment'
  local inactive=()
  for env in local dev staging prod; do
    if [ "$env" != "$app_env" ]; then inactive+=("$env"); fi
  done
  existing=$(cluster get namespace "${inactive[@]}" --ignore-not-found -o name)
  [ -z "$existing" ] || fail "cannot run $app_env alongside $existing"
  for resource in applicationsets appprojects applications; do
    crd=$(cluster get crd "$resource.argoproj.io" --ignore-not-found -o name)
    [ -n "$crd" ] || continue
    if [ "$resource" = applications ]; then
      existing=$(argocd get applications.argoproj.io -o 'custom-columns=PROJECT:.spec.project,DESTINATION:.spec.destination.namespace' --no-headers)
      existing=$(awk -v app="$app_env" '
        function foreign(value) {return value != app && value ~ /^(local|dev|staging|prod)$/}
        foreign($1) || foreign($2)' <<<"$existing")
    else
      existing=$(argocd get "$resource.argoproj.io" "${inactive[@]}" --ignore-not-found -o name)
    fi
    [ -z "$existing" ] || fail "cannot run $app_env alongside $existing"
  done
  platform_binding=$(cluster get namespace platform --ignore-not-found --no-headers -o "$columns")
  if [ -n "$platform_binding" ]; then
    awk -v env="$app_env" 'NF != 2 || $1 != "platform" || $2 != env {exit 1}' <<<"$platform_binding" ||
      fail "the platform namespace does not belong to $app_env, preserve the existing data"
  fi
  claims=$(cluster --namespace platform get pvc --no-headers -o "$columns")
  awk -v env="$app_env" 'NF && (NF != 2 || $2 != env) {exit 1}' <<<"$claims" ||
    fail "a platform volume does not belong to $app_env, preserve the existing data"
}

bind_platform() {
  [ -z "$platform_binding" ] || return 0
  cluster create namespace platform --dry-run=client --output yaml |
    cluster label --local --filename - "jaypay.io/environment=$app_env" --output yaml |
    cluster create --filename - >/dev/null
}

applications() {
  argocd get applications --selector "app.kubernetes.io/part-of=jaypay${1:+,app.kubernetes.io/component=$1}" \
    --output jsonpath='{range .items[*]}{.metadata.name} {.status.sync.revision}{.status.sync.revisions[*]} {.status.sync.status} {.status.health.status}{"\n"}{end}'
}

environment_git() {
  GIT_SSH_COMMAND="ssh -i $(printf %q "$K8S_ENV_REPO_KEY") -o IdentitiesOnly=yes -o BatchMode=yes" git "$@"
}

holds_values() {
  [ -n "$(find "$1" -mindepth 2 -maxdepth 2 -name '*.yaml' 2>/dev/null | head -n 1)" ]
}

unpinned_workloads() {
  local file name
  for file in "$1/$2"/*.yaml; do
    [ -e "$file" ] || continue
    name=$(basename "$file" .yaml)
    grep -Eqx "    $name: sha256:[0-9a-f]{64}" "$1/$2.yaml" 2>/dev/null || printf '%s ' "$name"
  done
}

install_argocd() {
  cluster apply --server-side --force-conflicts --filename "$argocd_install" >/dev/null
}

render_gateway() {
  local source=build/charts/envoy-gateway/local.yaml
  local selector='gateway[.]envoyproxy[.]io/owning-gateway-namespace: '
  [ "$(grep -cE "^[[:space:]]+${selector}local$" "$source")" = 1 ] ||
    fail "gateway-metrics needs a single local gateway namespace selector"
  sed -E "s|^([[:space:]]+${selector})local$|\1$app_env|" "$source" >"$state/gateway-$app_env.yaml"
}

install_envoy_gateway() {
  cluster apply --server-side --force-conflicts --filename "$state/gateway-$app_env.yaml" >/dev/null
}

gateway_system() { cluster --namespace envoy-gateway-system "$@"; }

install_kyverno() {
  cluster apply --server-side --force-conflicts --filename "$kyverno_install" >/dev/null 2>&1 && return
  wait_for_kyverno
  cluster apply --server-side --force-conflicts --filename "$kyverno_install" >/dev/null
}

wait_for_kyverno() {
  cluster --namespace kyverno rollout status deployment/kyverno-admission-controller --timeout=600s >/dev/null
}

wait_for_image_policies() {
  cluster wait imagevalidatingpolicy --all --for=jsonpath={.status.conditionStatus.ready}=true --timeout=300s >/dev/null
}

checks_provenance() {
  cluster label namespace "$1" "jaypay/image-provenance=$2" --overwrite >/dev/null
}

gateway_certificates() {
  local job=eg-gateway-helm-certgen deadline=$((SECONDS + 600))
  until gateway_system get secret envoy-gateway >/dev/null 2>&1; do
    [ "$SECONDS" -lt "$deadline" ] || fail "the certificate Job of Envoy Gateway made no Secret envoy-gateway in 600s"
    if [ "$(gateway_system get job "$job" --ignore-not-found --output 'jsonpath={.status.conditions[?(@.type=="Failed")].status}' 2>/dev/null)" = True ]; then
      log "the certificate Job of Envoy Gateway failed, creating it again: $(gateway_system logs "job/$job" --tail=3 2>&1 | tr '\n' ' ')"
      gateway_system delete job "$job" --ignore-not-found --wait >/dev/null
      with_retries install_envoy_gateway
    elif [ -z "$(gateway_system get job "$job" --ignore-not-found --output name 2>/dev/null)" ]; then
      log "the certificate Job of Envoy Gateway is gone and left no Secret, creating it again"
      with_retries install_envoy_gateway
    fi
    sleep "${K8S_POLL:-2}"
  done
}

report_restarts() {
  local restarted pod_namespace pod container text
  restarted=$(cluster get pods --all-namespaces --output json | python3 scripts/cluster/pod_restarts.py)
  if [ -z "$restarted" ]; then
    log "no container restarted"
    return
  fi
  while IFS=$'\t' read -r pod_namespace pod container text; do
    log "RESTARTED: $text"
    cluster --namespace "$pod_namespace" logs "$pod" --container "$container" --previous --tail=5 2>/dev/null | cut -c1-600 | sed 's/^/k8s:   /' || true
  done <<<"$restarted"
}

require_released_environment() {
  local clone=$1 env=$2 chart_repository=$3 unpulled unpinned chart
  grep -Eqx "chartRevision: *[0-9a-f]{40}" "$clone/$env/charts.yaml" 2>/dev/null ||
    fail "$env/charts.yaml of $K8S_ENV_REPO must set chartRevision to the full commit of $chart_repository whose charts $env runs"
  unpulled=$(cd "$clone" && grep -rlE "^ *(pullPolicy: *Never|tag: *working-tree) *$" "$env" | tr '\n' ' ' || true)
  [ -z "$unpulled" ] || fail "${unpulled% } of $K8S_ENV_REPO name an image that only make k8s-up loads, set a released tag and leave pullPolicy out"
  for chart in service frontend; do
    unpinned=$(unpinned_workloads "$clone/$env" "$chart")
    [ -z "$unpinned" ] || fail "$env/$chart.yaml of $K8S_ENV_REPO pins no digest of ${unpinned% }, which make deploy-dev and make promote-prod write"
  done
}

connect_repository() {
  argocd create secret generic environment-repository --from-literal=type=git --from-literal=url="$K8S_ENV_REPO" \
    --from-file=sshPrivateKey="$K8S_ENV_REPO_KEY" --dry-run=client --output yaml |
    cluster label --local --filename - argocd.argoproj.io/secret-type=repository --output yaml |
    argocd apply --server-side --filename - >/dev/null
}

wait_for_argocd() {
  local name
  argocd wait --for=condition=Established crd/applicationsets.argoproj.io crd/applications.argoproj.io --timeout=60s >/dev/null
  argocd rollout status statefulset/argocd-application-controller --timeout=600s >/dev/null
  for name in argocd-applicationset-controller argocd-repo-server argocd-redis; do
    argocd rollout status "deployment/$name" --timeout=600s >/dev/null
  done
}

wait_for_envoy_gateway() {
  cluster wait --for=condition=Established crd/gateways.gateway.networking.k8s.io crd/envoyproxies.gateway.envoyproxy.io --timeout=60s >/dev/null
  gateway_certificates
  gateway_system wait --for=condition=Available deployment/envoy-gateway deployment/valkey --timeout=600s >/dev/null
}
