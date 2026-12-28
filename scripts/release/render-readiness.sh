#!/bin/sh
set -eu
cd /tmp
mkdir -p converter/templates
printf 'apiVersion: v2\nname: converter\nversion: 0.0.0\n' >converter/Chart.yaml
cat >converter/templates/objects.yaml <<'YAML'
{{- $objects := dict "platform" (list) "settlement" (list) }}
{{- range $path, $_ := .Files.Glob "*.objects" }}
{{- range splitList "\n---\n" ($.Files.Get $path) }}
{{- $obj := fromYaml . }}
{{- if or (hasKey $obj "Error") (not (hasKey $obj "kind")) }}{{ fail "invalid object" }}{{ end }}
{{- if and (eq $obj.kind "ConfigMap") (eq $obj.metadata.name "prometheus-files") }}
{{- $_ := set $obj.data "prometheus.yml" (fromYaml (get $obj.data "prometheus.yml")) }}
{{- end }}
{{- $group := ternary "settlement" "platform" (hasPrefix "dev-" $path) }}
{{- $_ := set $objects $group (append (get $objects $group) $obj) }}
{{- end }}
{{- end }}
{{ mustToJson $objects }}
YAML
for name in prometheus alertmanager calls; do
  chart=dependency
  if [ "$name" = calls ]; then chart=network-policy; fi
  helm template "$name" "/input/deploy/charts/$chart" --namespace platform \
    -f "/input/platform/$chart.yaml" -f "/input/platform/$chart/$name.yaml" \
    --set-string clusterEnvironment=dev >"converter/$name.objects"
done
for name in databases settlement-clickhouse; do
  helm template "$name" /input/deploy/charts/dependency --namespace dev \
    -f /input/dev/dependency.yaml -f "/input/dev/dependency/$name.yaml" \
    --set-string clusterEnvironment=dev >"converter/dev-$name.objects"
done
helm template converter converter >result
grep '^{' result
