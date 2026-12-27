#!/bin/sh
set -eu

cd /tmp
mkdir -p converter/templates
printf 'apiVersion: v2\nname: converter\nversion: 0.0.0\n' >converter/Chart.yaml
cat >converter/templates/objects.yaml <<'YAML'
{{- $groups := dict }}
{{- range $path, $_ := .Files.Glob "*.rules" }}
{{- $items := list }}
{{- range splitList "\n---\n" ($.Files.Get $path) }}
{{- $item := fromYaml . }}
{{- if or (hasKey $item "Error") (not (hasKey $item "kind")) }}{{ fail "invalid rule" }}{{ end }}
{{- $items = append $items $item }}
{{- end }}
{{- $_ := set $groups (trimSuffix ".rules" $path) $items }}
{{- end }}
{{ mustToJson $groups }}
YAML

for group do
  set --
  if [ "$group" = platform ]; then set -- --set-string clusterEnvironment=dev; fi
  namespace=$(sed -n 's/^namespace: *//p' "/input/$group.yaml")
  test -n "$namespace"
  helm template gitops /input/gitops --namespace "$namespace" -f "/input/$group.yaml" \
    --set-string "environment=$group" --set-string "namespace=$namespace" \
    --set-string environmentRepoURL=https://environment.invalid/jaypay.git \
    --set pollSeconds=180 "$@" >"converter/$group.rules"
  awk '/^---/ && $0 != "---" {exit 1} /^\.\.\./ {exit 1}' "converter/$group.rules"
  cp "/input/$group.fixture" "converter/$group-candidate.rules"
done
helm template converter converter >result
grep '^{' result
