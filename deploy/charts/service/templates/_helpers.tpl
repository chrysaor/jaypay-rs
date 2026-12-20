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

{{- define "service.migrationSpec" }}
{{- $root := .root }}
{{- $step := .step }}
{{- $env := .env }}
{{- $image := .image }}
spec:
  backoffLimit: 3
  activeDeadlineSeconds: 900
  template:
    metadata:
      labels:
        app.kubernetes.io/name: {{ $step.name }}
        app.kubernetes.io/component: migration
        app.kubernetes.io/part-of: jaypay
    spec:
      serviceAccountName: {{ $root.Release.Name }}
      restartPolicy: Never
      automountServiceAccountToken: false
      enableServiceLinks: false
      securityContext:
        runAsNonRoot: true
        runAsUser: 10001
        runAsGroup: 10001
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: {{ $step.name }}
          image: {{ $image }}
          imagePullPolicy: {{ $root.Values.image.pullPolicy }}
          args: [{{ $step.command | quote }}]
          env:
            {{- range $name, $value := $env }}
            - name: {{ $name }}
              {{- if eq $name "OTEL_RESOURCE_ATTRIBUTES" }}
              value: {{ printf "%s,k8s.namespace.name=%s,k8s.job.name=%s" $value $root.Release.Namespace $step.name | quote }}
              {{- else }}
              value: {{ $value | quote }}
              {{- end }}
            {{- end }}
            {{- range $name, $key := $step.secretEnv }}
            - name: {{ $name }}
              valueFrom:
                secretKeyRef:
                  name: {{ $root.Values.secretName }}
                  key: {{ $key }}
            {{- end }}
          resources:
            {{- toYaml $root.Values.resources | nindent 12 }}
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: [ALL]
          volumeMounts:
            - name: tmp
              mountPath: /tmp
            {{- if $root.Values.authority }}
            - name: authority
              mountPath: /etc/jaypay/authority
              readOnly: true
            {{- end }}
      volumes:
        - name: tmp
          emptyDir: {}
        {{- if $root.Values.authority }}
        - name: authority
          configMap:
            name: {{ $root.Release.Name }}-authority
        {{- end }}
{{- end }}
