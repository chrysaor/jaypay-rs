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

: "${SETTLEMENT_COPY_PASSWORD:?the password with which settlement-clickhouse reads PostgreSQL}"
psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv password SETTLEMENT_COPY_PASSWORD
SELECT format('CREATE ROLE %I NOLOGIN', account)
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = account) \gexec
SELECT format('ALTER ROLE %I LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD %L', account, :'password')
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account \gexec
SQL

: "${WALLET_DATABASE_PASSWORD:?the password with which wallet-service signs in to its database}"
psql -d postgres -1 -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv password WALLET_DATABASE_PASSWORD
SELECT format('CREATE ROLE wallet LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD %L', :'password')
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'wallet') \gexec
ALTER ROLE wallet LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD :'password';
SELECT 'GRANT wallet TO CURRENT_USER WITH INHERIT TRUE, SET TRUE'
WHERE NOT (pg_has_role(current_user, 'wallet', 'USAGE') AND pg_has_role(current_user, 'wallet', 'SET')) \gexec
ALTER DATABASE wallet OWNER TO wallet;
SQL

psql -d wallet -1 -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
SELECT format('ALTER TABLE %I.%I OWNER TO wallet', n.nspname, c.relname)
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p', 'v', 'm') AND c.relowner <> 'wallet'::regrole \gexec
SQL

for database in $(sed -n 's/^CREATE DATABASE \([a-z_]*\);$/\1/p' /docker-entrypoint-initdb.d/01-databases.sql); do
  psql -d postgres -q -v ON_ERROR_STOP=1 -c "REVOKE CONNECT, TEMPORARY ON DATABASE $database FROM PUBLIC" >/dev/null
done
psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
GRANT CONNECT ON DATABASE payment TO clickhouse_payment;
GRANT CONNECT ON DATABASE money TO clickhouse_money;
GRANT CONNECT ON DATABASE wallet TO wallet;
SQL

psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
SELECT format('ALTER ROLE %I NOSUPERUSER NOREPLICATION NOBYPASSRLS', account)
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money', 'wallet']) AS account
WHERE (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) \gexec
SELECT 'REVOKE wallet FROM CURRENT_USER GRANTED BY CURRENT_USER'
WHERE NOT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)
  AND EXISTS (SELECT FROM pg_auth_members WHERE roleid = 'wallet'::regrole AND member = current_user::regrole AND grantor = current_user::regrole) \gexec
SQL
