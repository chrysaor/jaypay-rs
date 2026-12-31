use sqlx::{Connection, PgConnection};
use testcontainers::core::ExecCommand;

use super::Postgres;

const DATABASE: &str = "banking";
const OWNER: &str = "jaypay";
const THE_BANK_KEEPS_ITS_OWN: &str = "DO $$ DECLARE kept record; BEGIN \
       CREATE SCHEMA outside_the_backup; \
       FOR kept IN SELECT tablename FROM pg_tables \
           WHERE schemaname = 'public' AND tablename LIKE 'pretend_bank_%' LOOP \
         EXECUTE format('CREATE TABLE outside_the_backup.%I AS TABLE public.%I', kept.tablename, kept.tablename); \
       END LOOP; \
     END $$";
const THE_BANK_HAS_ITS_OWN_AGAIN: &str = "DO $$ DECLARE kept record; BEGIN \
       SET LOCAL session_replication_role = replica; \
       EXECUTE (SELECT 'TRUNCATE ' || string_agg(format('public.%I', tablename), ', ') \
                FROM pg_tables WHERE schemaname = 'outside_the_backup'); \
       FOR kept IN SELECT tablename FROM pg_tables WHERE schemaname = 'outside_the_backup' LOOP \
         EXECUTE format('INSERT INTO public.%I OVERRIDING SYSTEM VALUE SELECT * FROM outside_the_backup.%I', \
           kept.tablename, kept.tablename); \
       END LOOP; \
       FOR kept IN SELECT table_name, column_name FROM information_schema.columns \
           WHERE table_schema = 'public' AND table_name LIKE 'pretend_bank_%' AND is_identity = 'YES' LOOP \
         EXECUTE format('SELECT setval(pg_get_serial_sequence(%L, %L), max(%I)) FROM public.%I HAVING max(%I) IS NOT NULL', \
           'public.' || kept.table_name, kept.column_name, kept.column_name, kept.table_name, kept.column_name); \
       END LOOP; \
       DROP SCHEMA outside_the_backup CASCADE; \
     END $$";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bank {
    GoesBackWithTheDatabase,
    KeepsWhatItReceived,
}

pub struct Backup {
    file: String,
}

impl Backup {
    pub async fn of(postgres: &Postgres) -> Self {
        let file = format!("/tmp/{}.dump", uuid::Uuid::now_v7());
        ran(
            postgres,
            &["pg_dump", "-U", OWNER, "-Fc", "-f", &file, DATABASE],
        )
        .await;
        Self { file }
    }

    pub async fn restore(&self, postgres: &Postgres, bank: Bank) {
        if bank == Bank::KeepsWhatItReceived {
            as_the_owner(postgres, THE_BANK_KEEPS_ITS_OWN).await;
        }
        ran(
            postgres,
            &[
                "pg_restore",
                "-U",
                OWNER,
                "-d",
                DATABASE,
                "--clean",
                "--if-exists",
                "--single-transaction",
                "--exit-on-error",
                &self.file,
            ],
        )
        .await;
        if bank == Bank::KeepsWhatItReceived {
            as_the_owner(postgres, THE_BANK_HAS_ITS_OWN_AGAIN).await;
        }
    }
}

async fn as_the_owner(postgres: &Postgres, sql: &'static str) {
    let mut owner = PgConnection::connect(&postgres.url).await.unwrap();
    sqlx::raw_sql(sql).execute(&mut owner).await.unwrap();
    owner.close().await.unwrap();
}

async fn ran(postgres: &Postgres, command: &[&str]) {
    let mut run = postgres
        .container
        .exec(ExecCommand::new(command.iter().copied()))
        .await
        .unwrap();
    let said = run.stderr_to_vec().await.unwrap();
    assert_eq!(
        run.exit_code().await.unwrap(),
        Some(0),
        "{command:?}: {}",
        String::from_utf8_lossy(&said)
    );
}
