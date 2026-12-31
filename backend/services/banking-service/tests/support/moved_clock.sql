CREATE TABLE public.moved_clock (by interval NOT NULL);
INSERT INTO public.moved_clock VALUES ('0');
GRANT SELECT ON public.moved_clock TO PUBLIC;
CREATE FUNCTION public.now() RETURNS timestamptz LANGUAGE sql STABLE AS
  'SELECT pg_catalog.now() + by FROM public.moved_clock';
CREATE FUNCTION public.statement_timestamp() RETURNS timestamptz LANGUAGE sql STABLE AS
  'SELECT pg_catalog.statement_timestamp() + by FROM public.moved_clock';
CREATE FUNCTION public.clock_timestamp() RETURNS timestamptz LANGUAGE sql VOLATILE AS
  'SELECT pg_catalog.clock_timestamp() + by FROM public.moved_clock';
DO $$ DECLARE kept record; BEGIN
  FOR kept IN SELECT c.adrelid::regclass AS of_table, a.attname AS of_column,
        pg_get_expr(c.adbin, c.adrelid) AS given
      FROM pg_attrdef c JOIN pg_attribute a ON a.attrelid = c.adrelid AND a.attnum = c.adnum
      WHERE pg_get_expr(c.adbin, c.adrelid) ~ '^(now|statement_timestamp|clock_timestamp)\(\)$' LOOP
    EXECUTE format('ALTER TABLE %s ALTER COLUMN %I SET DEFAULT public.%s',
      kept.of_table, kept.of_column, kept.given);
  END LOOP;
  EXECUTE format('ALTER DATABASE %I SET search_path = public, pg_catalog', current_database());
END $$;
