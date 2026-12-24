use super::{
    ADMINISTRATOR, Connection, MIGRATOR, PgConnection, SERVICE, Server, bootstrap, code_of,
    generated, migrate,
};

const OLD: &str = "previous_money";
const ENTRY: &str = "INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('probe', now())";
const WRITES: [(&str, u64); 4] = [
    (ENTRY, 1),
    (
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount)
         SELECT 'probe', 'CASH', 'bank', 0 WHERE false",
        0,
    ),
    (
        "INSERT INTO payout_obligation (payment_id) SELECT 1 WHERE false",
        0,
    ),
    (
        "INSERT INTO payout_reservation (payment_id) SELECT 1 WHERE false",
        0,
    ),
];

async fn probe(connection: &mut PgConnection, allowed: bool) {
    for (statement, rows) in WRITES {
        let mut tx = connection.begin().await.unwrap();
        let result = sqlx::query(statement).execute(&mut *tx).await;
        tx.rollback().await.unwrap();
        if allowed {
            assert_eq!(result.unwrap().rows_affected(), rows, "{statement}");
        } else {
            let failure = result.expect_err(statement);
            assert_eq!(code_of(&failure).as_deref(), Some("42501"), "{statement}");
        }
    }
}

async fn terminate(admin: &mut PgConnection, pid: i32) {
    let stopped: bool = sqlx::query_scalar(
        "SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity
         WHERE pid = $1 AND usename = $2 AND datname = current_database()",
    )
    .bind(pid)
    .bind(OLD)
    .fetch_one(admin)
    .await
    .unwrap();
    assert!(stopped);
}

async fn pid(connection: &mut PgConnection) -> i32 {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn login_denied(server: &Server, password: &str) {
    let denied = server.signed_in_with(OLD, password).await.err().unwrap();
    assert_eq!(code_of(&denied).as_deref(), Some("28000"));
}

#[tokio::test]
async fn the_previous_writer_loses_cached_and_fresh_writes_and_its_unfinished_posting() {
    let server = Server::start().await;
    server.provisioned().await;
    bootstrap(&server.database(ADMINISTRATOR).await)
        .await
        .unwrap();
    migrate(&server.database(MIGRATOR).await).await.unwrap();
    let mut admin = server.connection(ADMINISTRATOR).await.unwrap();
    let password = generated();
    sqlx::raw_sql(
        "CREATE FUNCTION pg_temp.create_old_writer(text) RETURNS void LANGUAGE plpgsql AS $$
         BEGIN
             EXECUTE format('CREATE ROLE previous_money LOGIN PASSWORD %L', $1);
         EXCEPTION WHEN OTHERS THEN
             RAISE EXCEPTION 'Could not create the previous writer';
         END $$",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    sqlx::query("SELECT pg_temp.create_old_writer($1)")
        .bind(&password)
        .execute(&mut admin)
        .await
        .map_err(|error| code_of(&error))
        .unwrap();
    sqlx::raw_sql(
        "GRANT CONNECT ON DATABASE money TO previous_money;
         GRANT USAGE ON SCHEMA public TO previous_money;
         GRANT INSERT ON payout_obligation, payout_reservation TO previous_money;
         GRANT money_service TO previous_money WITH INHERIT TRUE, SET FALSE",
    )
    .execute(&mut admin)
    .await
    .unwrap();
    let mut cached = server.signed_in_with(OLD, &password).await.unwrap();
    let mut busy = server.signed_in_with(OLD, &password).await.unwrap();
    let busy_pid = pid(&mut busy).await;
    probe(&mut cached, true).await;
    let mut unfinished = busy.begin().await.unwrap();
    sqlx::query("INSERT INTO ledger_entry (entry_key, recorded_at) VALUES ('unfinished', now())")
        .execute(&mut *unfinished)
        .await
        .unwrap();

    sqlx::query("REVOKE INSERT ON payout_obligation, payout_reservation FROM previous_money")
        .execute(&mut admin)
        .await
        .unwrap();
    probe(&mut cached, true).await;
    sqlx::query("REVOKE money_service FROM previous_money")
        .execute(&mut admin)
        .await
        .unwrap();
    let mut fresh = server.signed_in_with(OLD, &password).await.unwrap();
    probe(&mut cached, false).await;
    probe(&mut fresh, false).await;
    sqlx::query("ALTER ROLE previous_money NOLOGIN")
        .execute(&mut admin)
        .await
        .unwrap();
    login_denied(&server, &password).await;
    for id in [busy_pid, pid(&mut cached).await, pid(&mut fresh).await] {
        terminate(&mut admin, id).await;
    }
    assert!(unfinished.commit().await.is_err());

    login_denied(&server, &password).await;
    probe(&mut server.connection(SERVICE).await.unwrap(), true).await;
    let rows: i64 = server.scalar(
        "SELECT (SELECT count(*) FROM ledger_entry) + (SELECT count(*) FROM ledger_line)
              + (SELECT count(*) FROM payout_obligation) + (SELECT count(*) FROM payout_reservation)",
    ).await;
    assert_eq!(rows, 0);
}
