#!/bin/sh
set -eu
cd /tmp
mkdir -p converter/templates
printf 'apiVersion: v2\nname: converter\nversion: 0.0.0\n' >converter/Chart.yaml
cat >converter/templates/objects.yaml <<'YAML'
{{- $objects := list }}
{{- range $path, $_ := .Files.Glob "*.objects" }}
{{- range splitList "\n---\n" ($.Files.Get $path) }}
{{- $obj := fromYaml . }}
{{- if or (hasKey $obj "Error") (not (hasKey $obj "kind")) }}{{ fail "invalid object" }}{{ end }}
{{- if and (eq $obj.kind "ConfigMap") (eq $obj.metadata.name "prometheus-files") }}
{{- $_ := set $obj.data "prometheus.yml" (fromYaml (get $obj.data "prometheus.yml")) }}
{{- end }}
{{- $objects = append $objects $obj }}
{{- end }}
{{- end }}
{{ mustToJson (dict "objects" $objects) }}
YAML
for name in prometheus alertmanager calls; do
  chart=dependency
  if [ "$name" = calls ]; then chart=network-policy; fi
  helm template "$name" "/input/deploy/charts/$chart" --namespace platform \
    -f "/input/platform/$chart.yaml" -f "/input/platform/$chart/$name.yaml" \
    --set-string clusterEnvironment=dev >"converter/$name.objects"
done
helm template converter converter >result
grep '^{' result
