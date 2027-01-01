#!/bin/sh
set -eu

out=$1
repository=$2

messages=$(mktemp)
render() {
  release=$1 chart=$2 target=$3
  shift 3
  if ! helm lint --strict --quiet "$chart" "$@" >"$messages" 2>&1 ||
    ! helm template "$release" "$chart" --namespace "$namespace" "$@" >"$target" 2>"$messages"; then
    cat "$messages" >&2
    echo "render-charts: $release from $chart $* failed" >&2
    exit 1
  fi
}

reject_platform() {
  if helm template prometheus deploy/charts/dependency --namespace platform \
    -f deploy/envs/platform/dependency.yaml -f deploy/envs/platform/dependency/prometheus.yaml \
    "$@" >"$messages" 2>&1; then
    echo "render-charts: prometheus accepted an unsafe environment selection ($*)" >&2
    exit 1
  fi
}
reject_platform
reject_platform --set-string clusterEnvironment=unknown
reject_platform --set-string clusterEnvironment=dev --set-string 'scrapeNamespaces[0]=dev,scrapeNamespaces[1]=prod'

mkdir -p "$out/ci"
namespace=ci
settlement=deploy/envs/dev/dependency/settlement-clickhouse.yaml
address=env.SETTLEMENT_POSTGRES_ADDRESS
external=database.example.internal:5432
authority=aws-rds-ap-northeast-1
reject_settlement() {
  if helm template settlement-clickhouse deploy/charts/dependency -f "$settlement" "$@" >"$messages" 2>&1; then
    echo "render-charts: settlement-clickhouse accepted unsafe PostgreSQL settings ($*)" >&2
    exit 1
  fi
}
reject_settlement --set-string "$address=$external"
reject_settlement --set-string "$address="
reject_settlement --set "$address=null"
reject_settlement --set-string "authority=$authority"
reject_settlement --set-string "$address=$external" --set-string authority=missing
reject_settlement --set-string "$address=127.0.0.1:5432" --set-string "authority=$authority"
reject_settlement --set-string "$address=database.example.internal:65536" --set-string "authority=$authority"
reject_settlement --set-string "$address=database.example.internal:5432|other.example.internal:5432" --set-string "authority=$authority"
reject_settlement --set-string 'env.SETTLEMENT_POSTGRES_ADDRESS=$(HOST):5432' --set-string "authority=$authority"
reject_settlement --set-string secretEnv.SETTLEMENT_POSTGRES_ADDRESS=OTHER
reject_settlement --set-string optionalSecretEnv.SETTLEMENT_POSTGRES_ADDRESS=OTHER
reject_settlement --set secretEnv.SETTLEMENT_COPY_PASSWORD=null
reject_settlement --set secretEnv.SETTLEMENT_READ_MODEL_PASSWORD=null
reject_settlement --set-string secretEnv.SETTLEMENT_READ_MODEL_PASSWORD=SETTLEMENT_COPY_PASSWORD
reject_settlement --set-string optionalSecretEnv.SETTLEMENT_COPY_PASSWORD=OTHER
reject_settlement --set-string env.PGSSLMODE=disable
printf 'env:\n  SETTLEMENT_COPY_PASSWORD: %s\n' "$(cat /proc/sys/kernel/random/uuid)" | reject_settlement -f -

settlement_revision() {
  render settlement-clickhouse deploy/charts/dependency "$1" \
    -f "$settlement" --set-string "$address=$2" --set-string "authority=$authority"
  if ! grep -q '^immutable: true$' "$1" ||
    [ "$(grep -Fc '<sslmode overridable="false">verify-full</sslmode>' "$1")" -ne 2 ] ||
    [ "$(grep -Fc '<sslrootcert overridable="false">/etc/jaypay/authority/authority.pem</sslrootcert>' "$1")" -ne 2 ] ||
    [ "$(grep -Fc '<addresses_expr from_env="SETTLEMENT_POSTGRES_ADDRESS" overridable="false"/>' "$1")" -ne 2 ] ||
    ! awk '$1 == "name:" && $2 ~ /^settlement-clickhouse-tls-/ { names[$2]++ }
           END { for (name in names) if (names[name] == 2) { print name; exit 0 }; exit 1 }' "$1"; then
    echo "render-charts: the external settlement Pod needs its own immutable TLS configuration" >&2
    exit 1
  fi
}
original=$(settlement_revision "$out/ci/settlement-clickhouse.yaml" "$external")
changed=$(settlement_revision "$(mktemp)" other.example.internal:5432)
if [ "$original" = "$changed" ]; then
  echo "render-charts: changing the settlement PostgreSQL endpoint reused the same configuration" >&2
  exit 1
fi

for values in deploy/charts/*/ci/*.yaml; do
  [ -e "$values" ] || continue
  chart=${values%/ci/*}
  name=${values##*/}
  release=${chart##*/}
  case $name in *--*) release=${name%%--*} ;; esac
  render "$release" "$chart" "$out/ci/${chart##*/}-$name" -f "$values"
done

for env_dir in deploy/envs/*; do
  env=${env_dir##*/}
  namespace=$(sed -n 's/^namespace: *//p' "$env_dir/gitops.yaml" 2>/dev/null)
  [ -n "$namespace" ] || { echo "render-charts: $env_dir/gitops.yaml sets no namespace" >&2; exit 1; }
  variants=$env
  if [ "$env" = platform ]; then
    variants="platform platform-dev platform-prod"
  fi
  for variant in $variants; do
    set --
    if [ "$env" = platform ]; then
      scope=${variant#platform-}
      [ "$scope" != platform ] || scope=local
      set -- --set-string "clusterEnvironment=$scope"
    fi
    mkdir -p "$out/$variant"
    render gitops deploy/charts/gitops "$out/$variant/gitops.yaml" -f "$env_dir/gitops.yaml" "$@"
    for workload in "$env_dir"/*/*.yaml; do
      group=${workload%/*}
      chart=${group##*/}
      name=${workload##*/}
      render "${name%.yaml}" "deploy/charts/$chart" "$out/$variant/$name" -f "$env_dir/$chart.yaml" -f "$workload" "$@"
    done
  done
done

for env_dir in "$repository"/*; do
  env=${env_dir##*/}
  namespace=$(sed -n 's/^namespace: *//p' "deploy/envs/$env/gitops.yaml" 2>/dev/null)
  [ -n "$namespace" ] || { echo "render-charts: deploy/envs/$env/gitops.yaml sets no namespace" >&2; exit 1; }
  for workload in "$env_dir"/*/*.yaml; do
    [ -e "$workload" ] || continue
    mkdir -p "$out/environment-repository-$env"
    group=${workload%/*}
    chart=${group##*/}
    name=${workload##*/}
    render "${name%.yaml}" "deploy/charts/$chart" "$out/environment-repository-$env/$name" -f "$env_dir/$chart.yaml" -f "$workload"
  done
done

namespace=platform
mkdir -p "$out/platform-external"
render gitops deploy/charts/gitops "$out/platform-external/gitops.yaml" -f deploy/charts/gitops/ci/environment-repository.yaml \
  --set-string environment=platform,namespace=platform,clusterEnvironment=dev

render jaypay deploy/charts/secrets "$out/platform-external/secrets.yaml" \
  -f deploy/charts/secrets/ci/jaypay--from-secrets-manager.yaml --set-string clusterEnvironment=dev

namespace=default
mkdir -p "$out/compose"
render gateway deploy/charts/gateway "$out/compose/gateway.yaml" -f infra/docker/gateway/values.yaml

converter=$(mktemp -d)
mkdir -p "$converter/templates"
printf 'apiVersion: v2\nname: to-json\nversion: 0.0.0\n' >"$converter/Chart.yaml"
cat >"$converter/templates/manifests.yaml" <<'EOF'
{{- range $path, $_ := .Files.Glob "rendered/*.yaml" }}
{{- range splitList "\n---\n" ($.Files.Get $path) }}
{{- with fromYaml . }}
---
{{ toJson . }}
{{- end }}
{{- end }}
{{- end }}
EOF
cat >"$converter/templates/config-files.yaml" <<'EOF'
{{- range $path, $_ := .Files.Glob "rendered/*.yaml" }}
{{- range splitList "\n---\n" ($.Files.Get $path) }}
{{- with fromYaml . }}
{{- if eq (get . "kind") "ConfigMap" }}
{{- $configMap := .metadata.name }}
{{- range $key, $text := .data }}
{{- $content := fromYaml $text }}
{{- if not (hasKey $content "Error") }}
---
{{ toJson (dict "configMap" $configMap "key" $key "content" $content) }}
{{- end }}
{{- end }}
{{- end }}
{{- end }}
{{- end }}
{{- end }}
EOF
mkdir -p "$out/config"
for env_dir in "$out"/*/; do
  env=$(basename "$env_dir")
  [ "$env" = config ] || [ "$env" = compose ] && continue
  rm -rf "$converter/rendered"
  cp -R "$env_dir" "$converter/rendered"
  helm template to-json "$converter" | grep '^{' >"$converter.json"
  grep -v '^{"configMap":' "$converter.json" >"$out/$env.json"
  grep '^{"configMap":' "$converter.json" >"$out/config/$env.json" || true
done

for namespace in dev platform prod; do
  rm -rf "$converter/rendered"
  mkdir "$converter/rendered"
  render gitops deploy/charts/gitops "$converter/rendered/policy.yaml" -f deploy/charts/gitops/ci/environment-repository.yaml \
    --set-string "environment=$namespace,namespace=$namespace,clusterEnvironment=dev" \
    --set policyOnly=true --set-string environmentRevision=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  helm template to-json "$converter" --show-only templates/manifests.yaml | grep '^{' >"$out/config/bootstrap-$namespace.json"
done

rm -rf "$converter/rendered"
mkdir "$converter/rendered"
cp "$out/compose/gateway.yaml" "$converter/rendered/gateway.yaml"
helm template to-json "$converter" --show-only templates/manifests.yaml | grep '^{' >"$out/config/compose-gateway.json"

mkdir "$converter/gitops"
for values in deploy/envs/*/gitops.yaml; do
  cp "$values" "$converter/gitops/$(basename "$(dirname "$values")").yaml"
done
cp deploy/charts/gitops/ci/environment-repository.yaml "$converter/gitops/ci.yaml"
cat >"$converter/templates/gitops.yaml" <<'EOF'
{{- range $path, $_ := .Files.Glob "gitops/*.yaml" }}
---
{{ toJson (dict "group" (trimSuffix ".yaml" (base $path)) "values" ($.Files.Get $path | fromYaml)) }}
{{- end }}
EOF
helm template to-json "$converter" --show-only templates/gitops.yaml | grep '^{' >"$out/config/gitops-inputs.json"
