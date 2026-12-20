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
  mkdir -p "$out/$env"
  render gitops deploy/charts/gitops "$out/$env/gitops.yaml" -f "$env_dir/gitops.yaml"
  for workload in "$env_dir"/*/*.yaml; do
    group=${workload%/*}
    chart=${group##*/}
    name=${workload##*/}
    render "${name%.yaml}" "deploy/charts/$chart" "$out/$env/$name" -f "$env_dir/$chart.yaml" -f "$workload"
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
