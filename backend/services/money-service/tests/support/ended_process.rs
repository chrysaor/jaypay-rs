use std::{net::SocketAddr, process::Stdio, time::Duration};

use axum::{
    Router,
    extract::Request,
    middleware::{Next, from_fn},
};
use jaypay_common::database::Database;
use sqlx::{Connection, PgConnection};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    time::{sleep, timeout},
};

use super::asked;

pub const DATABASE_OF_THE_PROCESS: &str = "ENDED_PROCESS_DATABASE";
const REPLIES_AFTER_MS: &str = "ENDED_PROCESS_REPLIES_AFTER_MS";
const SERVES: &str = "serves ";
const STARTS_WITHIN: Duration = Duration::from_secs(30);
pub const COMMITS_WITHIN: Duration = Duration::from_secs(30);
const BLOCKS_WITHIN: Duration = Duration::from_secs(15);
const PAUSE: i64 = 735;
const BLOCKED: &str = "SELECT pid FROM pg_locks \
     WHERE locktype = 'advisory' AND NOT granted AND classid = 0 AND objid = $1 AND objsubid = 1 LIMIT 1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    InCommit,
    Before,
    Committed,
}

impl Boundary {
    pub fn of_the(nth: usize) -> Self {
        [Self::InCommit, Self::Before, Self::Committed][nth % 3]
    }
}

pub struct Process {
    child: Child,
    pub serves: Vec<String>,
}

impl Process {
    pub async fn started(test: &str, database: &str, boundary: Boundary) -> Self {
        let replies_after = match boundary {
            Boundary::Committed => "60000",
            Boundary::InCommit | Boundary::Before => "0",
        };
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--ignored", "--nocapture"])
            .env(DATABASE_OF_THE_PROCESS, database)
            .env(REPLIES_AFTER_MS, replies_after)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let serves = timeout(STARTS_WITHIN, async {
            loop {
                let line = lines.next_line().await.unwrap();
                let line = line.expect("the process ended before it served");
                if let Some(serves) = line.strip_prefix(SERVES) {
                    break serves.split(' ').map(str::to_owned).collect();
                }
            }
        })
        .await
        .expect("the process did not serve");
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        Self { child, serves }
    }

    pub async fn killed(mut self) {
        self.child.kill().await.unwrap();
    }
}

pub fn replying_as_the_process(router: Router) -> Router {
    let late = Duration::from_millis(asked(REPLIES_AFTER_MS, 0));
    router.layer(from_fn(move |request: Request, next: Next| async move {
        let answer = next.run(request).await;
        sleep(late).await;
        answer
    }))
}

pub async fn serves_until_it_is_killed(addresses: &[SocketAddr]) {
    let named: Vec<String> = addresses.iter().map(ToString::to_string).collect();
    println!("{SERVES}{}", named.join(" "));
    std::future::pending::<()>().await;
}

pub struct Paused {
    holder: PgConnection,
    owner: Database,
    table: &'static str,
}

impl Paused {
    pub async fn on(
        owner: &Database,
        owner_url: &str,
        table: &'static str,
        change: &str,
        boundary: Boundary,
    ) -> Option<Self> {
        let trigger = match boundary {
            Boundary::Committed => return None,
            Boundary::Before => format!(
                "CREATE TRIGGER paused_by_the_test BEFORE {change} ON {table} \
                 FOR EACH ROW EXECUTE FUNCTION paused_by_the_test()"
            ),
            Boundary::InCommit => format!(
                "CREATE CONSTRAINT TRIGGER paused_by_the_test AFTER {change} ON {table} \
                 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION paused_by_the_test()"
            ),
        };
        let mut holder = PgConnection::connect(owner_url).await.unwrap();
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(PAUSE)
            .execute(&mut holder)
            .await
            .unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE OR REPLACE FUNCTION paused_by_the_test() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN PERFORM pg_advisory_xact_lock_shared({PAUSE}); RETURN NEW; END $$; {trigger}"
        )))
        .execute(owner.pool())
        .await
        .unwrap();
        Some(Self {
            holder,
            owner: owner.clone(),
            table,
        })
    }

    pub async fn reached(&self) -> i32 {
        timeout(BLOCKS_WITHIN, async {
            loop {
                let blocked: Option<i32> = sqlx::query_scalar(BLOCKED)
                    .bind(PAUSE)
                    .fetch_optional(self.owner.pool())
                    .await
                    .unwrap();
                if let Some(session) = blocked {
                    break session;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("no session reached the pause")
    }

    pub async fn lifted_until_the_session_is_gone(mut self, session: i32) {
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(PAUSE)
            .execute(&mut self.holder)
            .await
            .unwrap();
        timeout(BLOCKS_WITHIN, async {
            loop {
                let there: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE pid = $1)",
                )
                .bind(session)
                .fetch_one(self.owner.pool())
                .await
                .unwrap();
                if !there {
                    break;
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the session of the ended process stayed");
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP TRIGGER paused_by_the_test ON {}",
            self.table
        )))
        .execute(self.owner.pool())
        .await
        .unwrap();
    }
}

pub fn once_or_never(counted: &[i64]) -> Result<bool, String> {
    match counted {
        [first, rest @ ..]
            if rest.iter().all(|count| count == first) && (0..=1).contains(first) =>
        {
            Ok(*first == 1)
        }
        _ => Err(format!("{counted:?}")),
    }
}
