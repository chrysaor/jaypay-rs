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

namespace=local
rm -rf "$converter/rendered"
cp -R "$out/local" "$converter/rendered"
for workload in deploy/envs/local/service/*.yaml; do
  name=${workload##*/}
  render "${name%.yaml}" deploy/charts/service "$converter/rendered/$name" \
    -f deploy/envs/local/service.yaml -f "$workload" -f deploy/envs/local/jobs-apart.yaml
done
mkdir -p "$out/measured"
helm template to-json "$converter" | grep '^{' | grep -v '^{"configMap":' >"$out/measured/local-jobs-apart.json"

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
