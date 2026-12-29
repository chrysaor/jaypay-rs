use jaypay_business_zone::BusinessZone;
use jaypay_common::database::Database;
use time::{Date, OffsetDateTime, Time};

use super::business_zone;

const NOON: Time = match Time::from_hms(12, 0, 0) {
    Ok(noon) => noon,
    Err(_) => panic!("noon is a time of day"),
};

pub struct Clock {
    administrator: Database,
    zone: BusinessZone,
}

impl Clock {
    pub async fn at_noon(administrator: &Database) -> Self {
        let zone = business_zone();
        let today = zone.day_of(OffsetDateTime::now_utc()).unwrap();
        Self::showing(administrator, zone, today, NOON).await
    }

    pub async fn showing(
        administrator: &Database,
        zone: BusinessZone,
        day: Date,
        at: Time,
    ) -> Self {
        sqlx::raw_sql(
            "CREATE TABLE public.moved_clock (by interval NOT NULL); \
             INSERT INTO public.moved_clock VALUES ('0'); \
             GRANT SELECT ON public.moved_clock TO PUBLIC; \
             CREATE FUNCTION public.now() RETURNS timestamptz LANGUAGE sql STABLE AS \
               'SELECT pg_catalog.now() + by FROM public.moved_clock'; \
             CREATE FUNCTION public.statement_timestamp() RETURNS timestamptz LANGUAGE sql STABLE AS \
               'SELECT pg_catalog.statement_timestamp() + by FROM public.moved_clock'; \
             CREATE FUNCTION public.clock_timestamp() RETURNS timestamptz LANGUAGE sql VOLATILE AS \
               'SELECT pg_catalog.clock_timestamp() + by FROM public.moved_clock'; \
             DO $$ DECLARE kept record; BEGIN \
               FOR kept IN SELECT c.adrelid::regclass AS of_table, a.attname AS of_column, \
                     pg_get_expr(c.adbin, c.adrelid) AS given \
                   FROM pg_attrdef c JOIN pg_attribute a ON a.attrelid = c.adrelid AND a.attnum = c.adnum \
                   WHERE pg_get_expr(c.adbin, c.adrelid) ~ '^(now|statement_timestamp|clock_timestamp)\\(\\)$' LOOP \
                 EXECUTE format('ALTER TABLE %s ALTER COLUMN %I SET DEFAULT public.%s', \
                   kept.of_table, kept.of_column, kept.given); \
               END LOOP; \
               EXECUTE format('ALTER DATABASE %I SET search_path = public, pg_catalog', current_database()); \
             END $$",
        )
        .execute(administrator.pool())
        .await
        .unwrap();
        let clock = Self {
            administrator: administrator.clone(),
            zone,
        };
        clock.shows(day, at).await;
        clock
    }

    pub async fn shows(&self, day: Date, at: Time) {
        sqlx::query(
            "UPDATE public.moved_clock \
             SET by = (($1::date + $2::time) AT TIME ZONE $3) - pg_catalog.clock_timestamp()",
        )
        .bind(day)
        .bind(at)
        .bind(self.zone.name())
        .execute(self.administrator.pool())
        .await
        .unwrap();
    }
}
