{{- define "service.selectorLabels" -}}
app.kubernetes.io/name: {{ .Release.Name }}
{{- end }}

{{- define "service.labels" -}}
{{ include "service.selectorLabels" . }}
app.kubernetes.io/version: {{ include "service.version" . | quote }}
app.kubernetes.io/part-of: jaypay
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end }}

{{- define "service.version" -}}
{{- .Values.image.tag -}}
{{- end }}

{{- define "service.authority" -}}
{{- $path := printf "files/authorities/%s.pem" .Values.authority }}
{{- .Files.Get $path | required (printf "authority: %s is empty or missing" $path) }}
{{- end }}

{{- define "service.image" -}}
{{ printf "%s/jaypay-rs-%s:%s" .Values.image.registry .Release.Name .Values.image.tag }}{{ if ne .Values.image.pullPolicy "Never" }}@{{ required (printf "image.digests pins no digest of %s, which pulls from %s" .Release.Name .Values.image.registry) (get (.Values.image.digests | default dict) .Release.Name) }}{{ end }}
{{- end }}
