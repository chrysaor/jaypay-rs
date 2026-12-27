#!/bin/sh
set -eu

cd /tmp
mkdir -p converter/templates
printf 'apiVersion: v2\nname: converter\nversion: 0.0.0\n' > converter/Chart.yaml
cat > converter/templates/result.yaml <<'YAML'
{{- $objects := list }}
{{- range splitList "\n---\n" (.Files.Get "rendered.yaml") }}
{{- $object := fromYaml . }}
{{- if or (hasKey $object "Error") (not (hasKey $object "kind")) }}{{ fail "invalid object" }}{{ end }}
{{- $objects = append $objects $object }}
{{- end }}
{{ mustToJson (dict "objects" $objects) }}
YAML

helm package /deploy/charts/service >&2
base64 /tmp/service-*.tgz | tr -d '\n'
printf '\n'
for name do
  for chart in /deploy/charts/service /tmp/service-*.tgz; do
    helm template "$name" "$chart" --namespace dev -f /deploy/envs/dev/service.yaml \
      -f "/deploy/envs/dev/service/$name.yaml" > converter/rendered.yaml
    helm template converter converter > result
    grep '^{' result
  done
done
