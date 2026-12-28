{{- define "dependency.selectorLabels" -}}
app.kubernetes.io/name: {{ .Release.Name }}
{{- end }}

{{- define "dependency.labels" -}}
{{ include "dependency.selectorLabels" . }}
app.kubernetes.io/component: dependency
app.kubernetes.io/part-of: jaypay
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end }}

{{- define "dependency.metadata" -}}
metadata:
  name: {{ .Release.Name }}
  labels:
    {{- include "dependency.labels" . | nindent 4 }}
{{- end }}

{{- define "dependency.service" -}}
apiVersion: v1
kind: Service
{{ include "dependency.metadata" . }}
spec:
  selector:
    {{- include "dependency.selectorLabels" . | nindent 4 }}
  ports:
{{- end }}

{{- define "dependency.statefulSet" -}}
apiVersion: apps/v1
kind: StatefulSet
{{ include "dependency.metadata" . }}
spec:
  serviceName: {{ .Release.Name }}
  replicas: 1
  selector:
    matchLabels:
      {{- include "dependency.selectorLabels" . | nindent 6 }}
  template:
    metadata:
      labels:
        {{- include "dependency.labels" . | nindent 8 }}
      {{- with include "dependency.filesChecksum" . }}
      annotations:
        checksum/files: {{ . }}
      {{- end }}
    spec:
      automountServiceAccountToken: false
      enableServiceLinks: false
      securityContext:
        runAsNonRoot: true
        runAsUser: {{ .Values.user }}
        runAsGroup: {{ .Values.group }}
        fsGroup: {{ .Values.group }}
        fsGroupChangePolicy: OnRootMismatch
        seccompProfile:
          type: RuntimeDefault
{{- end }}

{{- define "dependency.container" -}}
name: {{ .Release.Name }}
image: {{ .Values.image }}
{{- with .Values.pullPolicy }}
imagePullPolicy: {{ . }}
{{- end }}
env:
  {{- range $name, $value := .Values.env }}
  - name: {{ $name }}
    value: {{ $value | quote }}
  {{- end }}
  {{- range $name, $key := .Values.secretEnv }}
  - name: {{ $name }}
    valueFrom:
      secretKeyRef:
        name: {{ $.Values.secretName }}
        key: {{ $key }}
  {{- end }}
  {{- range $name, $key := .Values.optionalSecretEnv }}
  - name: {{ $name }}
    valueFrom:
      secretKeyRef:
        name: {{ $.Values.secretName }}
        key: {{ $key }}
        optional: true
  {{- end }}
resources:
  {{- toYaml .Values.resources | nindent 2 }}
securityContext:
  allowPrivilegeEscalation: false
  readOnlyRootFilesystem: {{ .Values.readOnlyRootFilesystem }}
  capabilities:
    drop: [ALL]
{{- end }}

{{- define "dependency.scratchName" -}}
{{ trimPrefix "/" . | replace "/" "-" }}
{{- end }}

{{- define "dependency.scratchMounts" -}}
{{- range .Values.scratch }}
- name: {{ include "dependency.scratchName" . }}
  mountPath: {{ . }}
{{- end }}
{{- end }}

{{- define "dependency.scratchVolumes" -}}
{{- range .Values.scratch }}
- name: {{ include "dependency.scratchName" . }}
  emptyDir: {}
{{- end }}
{{- end }}

{{- define "dependency.dataClaim" -}}
volumeClaimTemplates:
  - metadata:
      name: data
      labels:
        {{- include "dependency.labels" . | nindent 8 }}
        {{- with .Values.clusterEnvironment }}
        jaypay.io/environment: {{ . | quote }}
        {{- end }}
    spec:
      accessModes: [ReadWriteOnce]
      resources:
        requests:
          storage: {{ .Values.storage }}
{{- end }}

{{- define "dependency.files" -}}
apiVersion: v1
kind: ConfigMap
metadata:
  name: {{ .root.Release.Name }}-files
  labels:
    {{- include "dependency.labels" .root | nindent 4 }}
data:
  {{- range $key, $path := .files }}
  {{ $key }}: {{ $.root.Files.Get $path | required (printf "%s is empty or missing" $path) | quote }}
  {{- end }}
{{- end }}

{{- define "dependency.filesChecksum" -}}
{{- $content := "" }}
{{- if and (eq .Release.Name "settlement-clickhouse") .Values.authority }}
{{- $content = printf "%s\n%s" .Values.env.SETTLEMENT_POSTGRES_ADDRESS (include "dependency.settlementData" .) }}
{{- else if eq .Release.Name "prometheus" }}
{{- $content = printf "%s\n%s" (include "dependency.prometheusConfig" .) (include "dependency.prometheusRules" .) }}
{{- else }}
{{- range $path, $_ := .Files.Glob (printf "files/%s**" .Release.Name) }}
{{- $content = printf "%s%s\n%s\n" $content $path ($.Files.Get $path) }}
{{- end }}
{{- with .Values.authority }}
{{- $content = printf "%s%s\n" $content (include "dependency.authority" $) }}
{{- end }}
{{- end }}
{{- with $content }}{{ sha256sum . }}{{ end }}
{{- end }}

{{- define "dependency.authority" -}}
{{- $path := printf "files/authorities/%s.pem" .Values.authority }}
{{- .Files.Get $path | required (printf "authority: %s is empty or missing" $path) }}
{{- end }}

{{- define "dependency.authorityConfigMap" -}}
{{- if .Values.authority }}
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: {{ .Release.Name }}-authority
  labels:
    {{- include "dependency.labels" . | nindent 4 }}
data:
  authority.pem: {{ include "dependency.authority" . | quote }}
{{- end }}
{{- end }}

{{- define "dependency.authorityMount" -}}
{{- if .Values.authority }}
- name: authority
  mountPath: /etc/jaypay/authority
  readOnly: true
{{- end }}
{{- end }}

{{- define "dependency.authorityVolume" -}}
{{- if .Values.authority }}
- name: authority
  configMap:
    name: {{ .Release.Name }}-authority
{{- end }}
{{- end }}
