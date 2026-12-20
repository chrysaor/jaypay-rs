#!/bin/sh
set -eu

export PGHOST="${PGHOST:-127.0.0.1}"
export PGUSER="${PGUSER:-$POSTGRES_USER}"

settlement_copy=${SETTLEMENT_COPY_PASSWORD:?the password with which settlement-clickhouse reads PostgreSQL}
wallet_signs_in=${WALLET_DATABASE_PASSWORD:?the password with which wallet-service signs in to its database}
money_service_signs_in=${MONEY_DATABASE_PASSWORD:?the password with which money-service signs in to its database}
money_migrator_signs_in=${MONEY_MIGRATOR_PASSWORD:?the password with which the migrations of money-service sign in to its database}
unset SETTLEMENT_COPY_PASSWORD WALLET_DATABASE_PASSWORD MONEY_DATABASE_PASSWORD MONEY_MIGRATOR_PASSWORD

until pg_isready -q; do
  sleep 1
done

for database in $(sed -n 's/^CREATE DATABASE \([a-z_]*\);$/\1/p' /docker-entrypoint-initdb.d/01-databases.sql); do
  found=$(psql -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = '$database'")
  if [ -z "$found" ]; then
    psql -d postgres -qc "CREATE DATABASE $database"
  fi
done

SETTLEMENT_COPY_PASSWORD=$settlement_copy psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv password SETTLEMENT_COPY_PASSWORD
SELECT format('CREATE ROLE %I NOLOGIN', account)
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = account) \gexec
SELECT format('ALTER ROLE %I LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD %L', account, :'password')
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money']) AS account \gexec
SQL

WALLET_DATABASE_PASSWORD=$wallet_signs_in psql -d postgres -1 -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv password WALLET_DATABASE_PASSWORD
SELECT pg_advisory_xact_lock(hashtext('jaypay roles of the databases'));
SELECT 'CREATE ROLE wallet NOLOGIN'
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

MONEY_DATABASE_PASSWORD=$money_service_signs_in MONEY_MIGRATOR_PASSWORD=$money_migrator_signs_in psql -d postgres -1 -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
\getenv service_password MONEY_DATABASE_PASSWORD
\getenv migrator_password MONEY_MIGRATOR_PASSWORD
SELECT pg_advisory_xact_lock(hashtext('jaypay roles of the databases'));
SELECT 'CREATE ROLE money_owner NOLOGIN'
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'money_owner') \gexec
ALTER ROLE money_owner NOLOGIN NOCREATEDB NOCREATEROLE;
SELECT format('CREATE ROLE %I NOLOGIN', account)
FROM unnest(ARRAY['money_migrator', 'money_service']) AS account
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = account) \gexec
ALTER ROLE money_migrator LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD :'migrator_password';
ALTER ROLE money_service LOGIN NOCREATEDB NOCREATEROLE NOINHERIT PASSWORD :'service_password';
SELECT format('REVOKE money_owner FROM %s CASCADE', member::regrole)
FROM pg_auth_members
WHERE roleid = 'money_owner'::regrole AND member <> current_user::regrole
  AND NOT (member = 'money_migrator'::regrole AND NOT inherit_option AND set_option AND NOT admin_option) \gexec
SELECT format('REVOKE %s FROM %s CASCADE', roleid::regrole, member::regrole)
FROM pg_auth_members
WHERE member <> current_user::regrole
  AND (member IN ('money_migrator'::regrole, 'money_service'::regrole)
       OR roleid IN ('money_migrator'::regrole, 'money_service'::regrole))
  AND NOT (roleid = 'money_owner'::regrole AND member = 'money_migrator'::regrole) \gexec
SELECT 'GRANT money_owner TO money_migrator WITH INHERIT FALSE, SET TRUE'
WHERE NOT EXISTS (
  SELECT FROM pg_auth_members
  WHERE roleid = 'money_owner'::regrole AND member = 'money_migrator'::regrole
    AND NOT inherit_option AND set_option AND NOT admin_option
) \gexec
SQL

for database in $(sed -n 's/^CREATE DATABASE \([a-z_]*\);$/\1/p' /docker-entrypoint-initdb.d/01-databases.sql); do
  psql -d postgres -q -v ON_ERROR_STOP=1 -v database="$database" >/dev/null <<'SQL'
SELECT format('REVOKE CONNECT, TEMPORARY ON DATABASE %I FROM PUBLIC', datname)
FROM pg_database WHERE datname = :'database' AND pg_has_role(current_user, datdba, 'USAGE') \gexec
SQL
done
psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
GRANT CONNECT ON DATABASE payment TO clickhouse_payment;
SELECT 'GRANT CONNECT ON DATABASE money TO clickhouse_money, money_migrator, money_service'
FROM pg_database WHERE datname = 'money' AND pg_has_role(current_user, datdba, 'USAGE') \gexec
GRANT CONNECT ON DATABASE wallet TO wallet;
SQL

psql -d postgres -q -v ON_ERROR_STOP=1 >/dev/null <<'SQL'
SELECT format('ALTER ROLE %I NOSUPERUSER NOREPLICATION NOBYPASSRLS', account)
FROM unnest(ARRAY['clickhouse_payment', 'clickhouse_money', 'wallet', 'money_owner', 'money_migrator', 'money_service']) AS account
WHERE (SELECT rolsuper FROM pg_roles WHERE rolname = current_user) \gexec
SQL

if [ "${MARK_PROVISIONED:-}" = true ]; then
  fingerprint=$(sha256sum "$0" | cut -c1-64)
  psql -d postgres -q -v ON_ERROR_STOP=1 -v fingerprint="$fingerprint" >/dev/null <<'SQL'
COMMENT ON DATABASE postgres IS :'fingerprint';
SQL
fi
