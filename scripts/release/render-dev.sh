#!/bin/sh
set -eu

mkdir -p /tmp/converter/templates
printf 'apiVersion: v2\nname: to-json\nversion: 0.0.0\n' >/tmp/converter/Chart.yaml
cat >/tmp/converter/templates/deployments.yaml <<'EOF'
{{- $deployments := list }}
{{- range splitList "\n---\n" (.Files.Get "rendered.yaml") }}
{{- $manifest := fromYaml . }}
{{- if hasKey $manifest "Error" }}{{ fail "invalid manifest" }}{{ end }}
{{- if eq (get $manifest "kind") "Deployment" }}
{{- $deployments = append $deployments $manifest }}
{{- end }}
{{- end }}
{{ mustToJson (dict "deployments" $deployments) }}
EOF

for side in expected actual; do
  cd "/input/$side/deploy"
  for name do
    helm template "$name" charts/service --namespace dev \
      -f envs/dev/service.yaml -f "envs/dev/service/$name.yaml" >/tmp/converter/rendered.yaml
    helm template to-json /tmp/converter >/tmp/result
    grep '^{' /tmp/result
  done
done
