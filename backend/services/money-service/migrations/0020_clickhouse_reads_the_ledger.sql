DO $$
BEGIN
    CREATE ROLE clickhouse_money NOLOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION;
EXCEPTION
    WHEN duplicate_object OR unique_violation THEN NULL;
END
$$;

GRANT SELECT ON ledger_entry, ledger_line TO clickhouse_money;
