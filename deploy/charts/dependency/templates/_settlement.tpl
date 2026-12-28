{{- define "dependency.checkSettlement" -}}
{{- $address := required "settlement-clickhouse requires SETTLEMENT_POSTGRES_ADDRESS" .Values.env.SETTLEMENT_POSTGRES_ADDRESS }}
{{- if or (ne (len .Values.env) 2) (ne .Values.env.CLICKHOUSE_SKIP_USER_SETUP "1") }}
{{- fail "settlement-clickhouse requires only the PostgreSQL address and CLICKHOUSE_SKIP_USER_SETUP=1 in env" }}
{{- end }}
{{- $copy := .Values.secretEnv.SETTLEMENT_COPY_PASSWORD }}
{{- $read := .Values.secretEnv.SETTLEMENT_READ_MODEL_PASSWORD }}
{{- if or .Values.optionalSecretEnv (ne (len .Values.secretEnv) 2) (not $copy) (not $read) (eq $copy $read) }}
{{- fail "settlement-clickhouse requires distinct copy and read password references in secretEnv only" }}
{{- end }}
{{- if eq $address "postgres:5432" }}
{{- if .Values.authority }}{{ fail "the in-cluster PostgreSQL address cannot select an external authority" }}{{ end }}
{{- else }}
{{- $endpoint := splitList ":" $address }}
{{- if not (regexMatch `^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])?:[1-9][0-9]{0,4}$` $address) }}
{{- fail "settlement-clickhouse requires one PostgreSQL DNS name and port" }}
{{- end }}
{{- if or (gt (len (first $endpoint)) 253) (gt (atoi (last $endpoint)) 65535) (not .Values.authority) }}
{{- fail "settlement-clickhouse requires a valid PostgreSQL endpoint and a packaged authority" }}
{{- end }}
{{- end }}
{{- end }}

{{- define "dependency.settlementData" -}}
{{- $config := .Files.Get "files/settlement-clickhouse/config.d/settlement.xml" }}
{{- $users := .Files.Get "files/settlement-clickhouse/users.d/settlement.xml" | required "missing settlement users XML" }}
{{- $address := `<addresses_expr from_env="SETTLEMENT_POSTGRES_ADDRESS"/>` }}
{{- if ne (len (splitList $address $config)) 3 }}
{{- fail "expected both settlement PostgreSQL collections" }}
{{- end }}
{{- $tls := `<addresses_expr from_env="SETTLEMENT_POSTGRES_ADDRESS" overridable="false"/>
            <sslmode overridable="false">verify-full</sslmode>
            <sslrootcert overridable="false">/etc/jaypay/authority/authority.pem</sslrootcert>` }}
{{- dict "config.xml" (replace $address $tls $config) "users.xml" $users "authority.pem" (include "dependency.authority" .) | mustToJson }}
{{- end }}
