{{- define "gateway.labels" -}}
app.kubernetes.io/name: {{ .Release.Name }}
app.kubernetes.io/part-of: jaypay
{{- end }}

{{- define "gateway.backendRef" -}}
- group: gateway.envoyproxy.io
  kind: Backend
  name: {{ . }}
{{- end }}

{{- define "gateway.siteHeaders" -}}
- type: ResponseHeaderModifier
  responseHeaderModifier:
    set:
      - name: Content-Security-Policy
        value: "default-src 'self'; connect-src 'self'{{ with . }} {{ . }}{{ end }}; base-uri 'none'; object-src 'none'; form-action 'self'; frame-ancestors 'none'"
      - name: Referrer-Policy
        value: no-referrer
      - name: X-Content-Type-Options
        value: nosniff
      - name: Permissions-Policy
        value: "camera=(), geolocation=(), microphone=(), payment=(), usb=()"
      - name: Cross-Origin-Opener-Policy
        value: same-origin
      - name: Cross-Origin-Embedder-Policy
        value: require-corp
      - name: Cross-Origin-Resource-Policy
        value: same-origin
    remove:
      - Server
{{- end }}

{{- define "gateway.staffRoutes" -}}
{{- $names := dict }}
{{- range .Values.adminConsole.routes }}
{{- if not (hasKey $.Values.staff.roles .role) }}{{ fail (printf "the route %s %s needs the role %s, which staff.roles does not list" .method .path .role) }}{{ end }}
{{- if not (hasKey $.Values.adminConsole.services .service) }}{{ fail (printf "the route %s %s goes to %s, which adminConsole.services does not list" .method .path .service) }}{{ end }}
{{- $_ := set $names (printf "admin-%s-%s" .role .service) (dict "role" .role "service" .service) }}
{{- end }}
{{- toJson $names }}
{{- end }}

{{- define "gateway.customerRoutes" -}}
{{- $names := dict }}
{{- range .Values.customerSite.routes }}
{{- $open := default false .open }}
{{- $_ := set $names (printf "web-%s-%s" (ternary "open" "api" $open) .service) (dict "open" $open "service" .service) }}
{{- end }}
{{- toJson $names }}
{{- end }}

{{- define "gateway.settlementRoutes" -}}
{{- $site := .Values.settlementSite }}
{{- $names := dict }}
{{- range $site.routes }}
{{- if not (hasKey $site.views .view) }}{{ fail (printf "the route %s %s belongs to the view %s, which settlementSite.views does not list" .method .path .view) }}{{ end }}
{{- if not (hasKey $site.roles .role) }}{{ fail (printf "the route %s %s needs the role %s, which settlementSite.roles does not list" .method .path .role) }}{{ end }}
{{- if not (hasKey $site.services .service) }}{{ fail (printf "the route %s %s goes to %s, which settlementSite.services does not list" .method .path .service) }}{{ end }}
{{- $_ := set $names (printf "settlement-%s-%s" .view (trimPrefix "settlement-" .role)) (dict "view" .view "role" .role "service" .service) }}
{{- end }}
{{- toJson $names }}
{{- end }}

{{- define "gateway.serviceAudiences" -}}
{{- $audiences := dict }}
{{- range (list .Values.adminConsole.services .Values.customerSite.services .Values.settlementSite.services) }}
{{- range $prefix, $backend := . }}
{{- if and (hasKey $audiences $prefix) (ne (get $audiences $prefix) $backend) }}{{ fail (printf "/api/%s/ goes to %s on one site and to %s on another" $prefix (get $audiences $prefix) $backend) }}{{ end }}
{{- $_ := set $audiences $prefix $backend }}
{{- end }}
{{- end }}
{{- toJson $audiences }}
{{- end }}

{{- define "gateway.merchantRoutes" -}}
{{- $names := dict }}
{{- range .Values.customerSite.merchantRoutes }}
{{- $_ := set $names (printf "web-merchant-%s" .service) .service }}
{{- end }}
{{- toJson $names }}
{{- end }}
