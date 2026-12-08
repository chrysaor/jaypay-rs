{{- define "admission-policy.name" -}}
jaypay-{{ .root.Release.Namespace }}-{{ .rule }}
{{- end }}

{{- define "admission-policy.labels" -}}
app.kubernetes.io/name: {{ include "admission-policy.name" . }}
app.kubernetes.io/component: admission-policy
app.kubernetes.io/part-of: jaypay
helm.sh/chart: {{ printf "%s-%s" .root.Chart.Name .root.Chart.Version }}
{{- end }}

{{- define "admission-policy.every" -}}
{{- $parts := list }}
{{- range .groups }}
{{- $parts = append $parts (printf "variables.%s.all(c, %s)" . $.check) }}
{{- end }}
{{- join " && " $parts }}
{{- end }}

{{- define "admission-policy.policy" -}}
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingAdmissionPolicy
metadata:
  name: {{ include "admission-policy.name" . }}
  labels:
    {{- include "admission-policy.labels" . | nindent 4 }}
spec:
  failurePolicy: Fail
  matchConstraints:
    resourceRules:
      - apiGroups: [""]
        apiVersions: [v1]
        operations: [CREATE, UPDATE]
        resources: [pods, pods/ephemeralcontainers]
  variables:
    - name: containers
      expression: object.spec.containers
    - name: initContainers
      expression: "has(object.spec.initContainers) ? object.spec.initContainers : []"
    - name: ephemeralContainers
      expression: "has(object.spec.ephemeralContainers) ? object.spec.ephemeralContainers : []"
{{- end }}

{{- define "admission-policy.binding" -}}
apiVersion: admissionregistration.k8s.io/v1
kind: ValidatingAdmissionPolicyBinding
metadata:
  name: {{ include "admission-policy.name" . }}
  labels:
    {{- include "admission-policy.labels" . | nindent 4 }}
spec:
  policyName: {{ include "admission-policy.name" . }}
  validationActions: {{ toJson .root.Values.validationActions }}
  matchResources:
    namespaceSelector:
      matchLabels:
        kubernetes.io/metadata.name: {{ .root.Release.Namespace }}
{{- end }}
