{{- define "spring-service.selectorLabels" -}}
app.kubernetes.io/name: {{ .Release.Name }}
{{- end }}

{{- define "spring-service.labels" -}}
{{ include "spring-service.selectorLabels" . }}
app.kubernetes.io/version: {{ include "spring-service.version" . | quote }}
app.kubernetes.io/part-of: jaypay
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end }}

{{- define "spring-service.pulled" -}}
{{- $source := get ((.Files.Get "files/service-images.yaml" | fromYaml).services | default dict) .Release.Name | default dict -}}
{{- if eq ($source.pull_policy | default "") "missing" }}{{ $source.image }}{{ end -}}
{{- end }}

{{- define "spring-service.version" -}}
{{- with include "spring-service.pulled" . }}{{ regexReplaceAll "^[^:]+:([^@]+)@.*$" . "${1}" }}{{ else }}{{ $.Values.image.tag }}{{ end -}}
{{- end }}
