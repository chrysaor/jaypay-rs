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
