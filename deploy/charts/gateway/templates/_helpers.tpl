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
{{- $moved := default "" .moved }}
{{- $roles := default false .roles }}
{{- $_ := set $names (printf "admin-%s-%s%s%s" .role .service (ternary (printf "-to-%s" $moved) "" (ne $moved "")) (ternary "-with-roles" "" $roles)) (dict "role" .role "service" .service "moved" $moved "roles" $roles) }}
{{- end }}
{{- toJson $names }}
{{- end }}

{{- define "gateway.customerRoutes" -}}
{{- $names := dict }}
{{- range .Values.customerSite.routes }}
{{- $open := default false .open }}
{{- $moved := default "" .moved }}
{{- $_ := set $names (printf "web-%s-%s%s" (ternary "open" "api" $open) .service (ternary (printf "-to-%s" $moved) "" (ne $moved ""))) (dict "open" $open "service" .service "moved" $moved) }}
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

{{- define "gateway.movedRoutes" -}}
{{- $starts := dict }}
{{- range $site := list .Values.adminConsole .Values.customerSite }}
{{- range $route := $site.routes }}
{{- if $route.moved }}
{{- if not (hasKey $site.services $route.moved) }}{{ fail (printf "the route %s %s moved to %s, which the services of its site do not list" $route.method $route.path $route.moved) }}{{ end }}
{{- $start := printf "/api/%s%s" $route.service (regexFind "^[A-Za-z0-9/_-]+" $route.path) }}
{{- $backend := get $site.services $route.moved }}
{{- if and (hasKey $starts $start) (ne (get $starts $start) $backend) }}{{ fail (printf "the routes that start with %s moved to %s and to %s" $start (get $starts $start) $backend) }}{{ end }}
{{- $_ := set $starts $start $backend }}
{{- end }}
{{- end }}
{{- end }}
{{- range $site := list .Values.adminConsole .Values.customerSite }}
{{- range $route := $site.routes }}
{{- if not $route.moved }}
{{- $kept := printf "/api/%s%s" $route.service (regexFind "^[A-Za-z0-9/_-]+" $route.path) }}
{{- range $start, $backend := $starts }}
{{- if or (hasPrefix $start $kept) (hasPrefix $kept $start) }}{{ fail (printf "the route %s %s stays with its service, but its path cannot be told from the routes under %s, which moved to %s, so it would get the service token of the wrong service" $route.method $route.path $start $backend) }}{{ end }}
{{- end }}
{{- end }}
{{- end }}
{{- end }}
{{- toJson $starts }}
{{- end }}
