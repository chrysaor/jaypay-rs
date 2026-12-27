use std::time::Instant;

use money_service::adapter::cash_pass::{CASH_PASS_LEASED_FOR, WATCHED_DAYS};
use support::asked;

use super::{
    pairing::turned,
    seeded::{Flows, made},
    *,
};

const JUDGEMENT: [&str; 2] = ["WITH pass AS (%", "WITH day AS (%"];
const LOOKS_AT_MOST: usize = 8;

fn fills(matches: u64, open: u64) -> Vec<String> {
    let made = "measured_match made JOIN ledger_line line \
        ON line.entry_key = made.name AND line.account_type = 'WALLET'";
    vec![
        format!(
            "CREATE TABLE measured_day AS \
               SELECT day, cut_off, watermark, row_number() OVER (ORDER BY day) - 1 AS nth, \
                 count(*) OVER () AS days \
               FROM (SELECT DISTINCT ON (day) day, cut_off, watermark FROM bank_balance_accepted_basis \
                 WHERE day > (SELECT statement_day FROM cash_genesis) ORDER BY day, number DESC) basis; \
             CREATE TABLE measured_match AS \
               SELECT n, 'measured-' || n AS name, ledger.day AS ledger_day, \
                 ledger.cut_off - interval '1 hour' AS occurred_at, \
                 (ledger.watermark::text::bigint - 1)::text::xid8 AS ledger_xid, bank.day AS bank_day \
               FROM generate_series(1, {matches}) n \
               JOIN measured_day ledger ON ledger.nth = n % ledger.days \
               JOIN measured_day bank ON bank.nth = CASE WHEN (n / ledger.days) % 10 = 0 \
                 THEN least(ledger.nth + 1, ledger.days - 1) ELSE ledger.nth END; \
             INSERT INTO ledger_entry (entry_key, recorded_at, posting_xid) \
               SELECT name, occurred_at, ledger_xid FROM measured_match"
        ),
        "INSERT INTO ledger_line (entry_key, account_type, account_owner, amount, currency, posting_xid) \
           SELECT name, side.account_type, side.owner, side.amount, 'KRW', ledger_xid \
           FROM measured_match, (VALUES ('WALLET', '7', 1), ('FEE_REVENUE', '', -1)) \
             side (account_type, owner, amount)"
            .to_owned(),
        format!(
            "INSERT INTO cash_allocation (account, currency, request_id, statement_day, revision, ledger_day) \
               SELECT '{ACCOUNT}', 'KRW', name, bank_day, 1, ledger_day FROM measured_match"
        ),
        format!(
            "INSERT INTO cash_allocation_bank (account, currency, request_id, transaction_number, amount, \
                 booked_second, booked_nanosecond) \
               SELECT '{ACCOUNT}', 'KRW', name, 1000000000 + n, 1, 0, 0 FROM measured_match; \
             INSERT INTO expected_cash_movement (movement, account, currency, request_id, line_id, entry_key, \
                 amount) \
               SELECT made.name, '{ACCOUNT}', 'KRW', made.name, line.line_id, made.name, 1 FROM {made}"
        ),
        format!(
            "INSERT INTO cash_item (account, currency, side, line_id, entry_key, amount, occurred_at, first_day, \
                 state, ledger_xid, closed_at) \
               SELECT '{ACCOUNT}', 'KRW', 'LEDGER', line.line_id, made.name, 1, made.occurred_at, \
                 made.ledger_day, 'UNMATCHED', made.ledger_xid, now() \
               FROM {made}; \
             INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
                 statement_revision, request_id, amount, occurred_at, first_day, state, closed_at) \
               SELECT '{ACCOUNT}', 'KRW', 'BANK', 1000000000 + n, bank_day, 1, name, 1, occurred_at, bank_day, \
                 'UNMATCHED', now() \
               FROM measured_match; \
             INSERT INTO cash_item (account, currency, side, transaction_number, statement_day, \
                 statement_revision, request_id, amount, occurred_at, first_day, state) \
               SELECT '{ACCOUNT}', 'KRW', 'BANK', 3000000000 + n, day.day, 1, 'measured-open-' || n, 1, \
                 day.cut_off - interval '1 hour', day.day, 'UNMATCHED' \
               FROM generate_series(1, {open}) n JOIN measured_day day ON day.nth = n % day.days; \
             DROP TABLE measured_match, measured_day"
        ),
    ]
}

async fn longest_judgement(books: &Books, stop: tokio::sync::oneshot::Receiver<()>) -> f64 {
    let watch = books.postgres.owner().await;
    let mut stop = stop;
    let mut longest: f64 = 0.0;
    loop {
        let running: Option<f64> = sqlx::query_scalar(
            "SELECT max(extract(epoch FROM clock_timestamp() - query_start))::float8 \
             FROM pg_stat_activity WHERE state = 'active' AND query LIKE ANY($1) AND pid <> pg_backend_pid()",
        )
        .bind(JUDGEMENT)
        .fetch_one(watch.pool())
        .await
        .unwrap();
        longest = longest.max(running.unwrap_or(0.0));
        if stop.try_recv().is_ok() {
            return longest;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_days_read_are_judged_again_over_many_matches_and_open_lines() {
    let days: usize = asked("CASH_JUDGED_DAYS", 7);
    let matches: u64 = asked("CASH_JUDGED_MATCHES", 2000);
    let open: u64 = asked("CASH_JUDGED_OPEN", 200);
    let timing = CashTiming {
        leased_for: CASH_PASS_LEASED_FOR,
        watch: Watch {
            days: WATCHED_DAYS,
            ..QUICK.watch
        },
        ..QUICK
    };
    let began = Instant::now();
    let (books, pass) = made(1, days, Flows::ThatSettle, None)
        .played_out(timing)
        .await;
    let played = began.elapsed();
    let began = Instant::now();
    assert!(matches!(turned(&pass).await, Some(Looked::Whole { .. })));
    let quiet = began.elapsed();
    let results = "SELECT count(*) FROM cash_bridge_result";
    let before = books.counted(results).await;
    let began = Instant::now();
    for fill in fills(matches, open) {
        books
            .sql(&format!(
                "SET statement_timeout = 0; SET lock_timeout = 0; {fill}; ANALYZE; RESET lock_timeout; \
                 RESET statement_timeout"
            ))
            .await;
    }
    let filled = began.elapsed();
    let mut looks = Vec::new();
    let mut looked = None;
    let mut judged = 0;
    while judged == 0 && looks.len() < LOOKS_AT_MOST {
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let began = Instant::now();
        let (now, longest) = tokio::join!(
            async {
                let looked = turned(&pass).await;
                stop.send(()).unwrap();
                looked
            },
            longest_judgement(&books, stopped)
        );
        judged = books.counted(results).await - before;
        looks.push(format!(
            "{now:?}:{:.3}s:statement={longest:.3}s:judged={judged}",
            began.elapsed().as_secs_f64()
        ));
        looked = now;
    }
    let read = books
        .counted(
            "SELECT count(DISTINCT statement_day) FROM cash_bridge_result \
             WHERE judged_at >= (SELECT max(judged_at) FROM cash_bridge_result)",
        )
        .await;
    println!(
        "measured judgement: days_played={days} matches={matches} items={} open_lines={open} \
         played_in={:.1}s filled_in={:.1}s quiet_look={:.3}s looks={looks:?} \
         days_judged_again={judged} of_one_look={read}",
        2 * matches + open,
        played.as_secs_f64(),
        filled.as_secs_f64(),
        quiet.as_secs_f64(),
    );
    assert!(matches!(looked, Some(Looked::Whole { .. })), "{looked:?}");
    assert!(judged > 0);
    assert_eq!(
        books
            .counted("SELECT count(*) FROM cash_item WHERE closed_at IS NOT NULL AND entry_key LIKE 'measured-%'")
            .await,
        i64::try_from(matches).unwrap()
    );
}
