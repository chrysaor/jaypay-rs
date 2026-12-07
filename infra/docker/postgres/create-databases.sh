#!/bin/sh
set -eu

export PGHOST="${PGHOST:-127.0.0.1}"
export PGUSER="${PGUSER:-$POSTGRES_USER}"

until pg_isready -q; do
  sleep 1
done

for database in $(sed -n 's/^CREATE DATABASE \([a-z_]*\);$/\1/p' /docker-entrypoint-initdb.d/01-databases.sql); do
  found=$(psql -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = '$database'")
  if [ -z "$found" ]; then
    psql -d postgres -qc "CREATE DATABASE $database"
  fi
done

psql -d postgres -q -v ON_ERROR_STOP=1 -v password="${SETTLEMENT_COPY_PASSWORD:?the password with which settlement-clickhouse reads PostgreSQL}" >/dev/null <<'SQL'
SELECT format('CREATE ROLE %I NOLOGIN', account)
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = account) \gexec
SELECT format('ALTER ROLE %I LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION PASSWORD %L', account, :'password')
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account \gexec
SQL
