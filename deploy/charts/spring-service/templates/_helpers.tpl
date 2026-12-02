{{- define "spring-service.selectorLabels" -}}
app.kubernetes.io/name: {{ .Release.Name }}
{{- end }}

{{- define "spring-service.labels" -}}
{{ include "spring-service.selectorLabels" . }}
app.kubernetes.io/version: {{ include "spring-service.version" . | quote }}
app.kubernetes.io/part-of: jaypay
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end }}

{{- define "spring-service.version" -}}
{{- .Values.image.tag -}}
{{- end }}
