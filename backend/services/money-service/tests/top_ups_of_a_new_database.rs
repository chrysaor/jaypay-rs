mod support;

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use money_service::{
    OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT, OLD_TOP_UPS_NOT_RETIRED,
    RETIREMENT_OF_THE_RELEASE_BEFORE,
    adapter::{
        approvals::RESOLVE_REVIEW,
        persistence::legacy_top_up_work,
        recharge::{Recharge, STEPS, TIMEOUT, WALLET_RECHARGED},
    },
    application::DRAIN_VERSION,
    domain::LegacyNotices,
    starts_after_the_old_top_ups,
};
use outlast::saga::Saga;
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use support::{
    Money, Postgres,
    banking::Banking,
    change_body, new_request_id,
    old_top_ups::{self, Left},
};
use tokio::time::{Instant, sleep};

const THE_MIGRATION: &str = include_str!("../migrations/0083_top_ups_retired_from_the_start.sql");
const THE_RELEASE_BEFORE: i64 = 82;
const KEPT: &str = "\
SELECT jsonb_build_array((SELECT to_jsonb(kept) FROM top_up_admission kept), \
  (SELECT jsonb_agg(kept) FROM top_up_retirement kept))::text";
const BORN: &str = "\
SELECT count(*) FROM top_up_retirement retirement \
JOIN top_up_admission admission ON admission.closed_at = retirement.admission_closed_at \
WHERE retirement.method = 'FRESH_INSTALL' AND admission.closed_by = 'money-service'";
const WAITS_FOR_THE_ADMISSION: &str = "\
SELECT count(*) FROM pg_stat_activity WHERE wait_event_type = 'Lock' \
AND query LIKE '%top_up_admission%' AND pid <> pg_backend_pid()";
const A_PERSON_RETIRED_THEM: &str = "\
INSERT INTO top_up_retirement (retirement_id, method, drain_version, admission_closed_at, certified_by, \
  reason_code, reason_note, drain, legacy_top_ups, notices_expected, notice_set_digest, \
  notice_evidence_digest, notice_evidence_reference) \
SELECT gen_random_uuid(), 'CERTIFIED', 2, closed_at, 'ops-admin', 'OTHER', 'Every old top-up is settled.', \
  '{}', 3, 0, repeat('0', 64), repeat('0', 64), 'an issue' FROM top_up_admission";
const A_RETIREMENT_BESIDE_AN_OPEN_ADMISSION: &str = "\
INSERT INTO top_up_retirement (retirement_id, method, drain_version, admission_closed_at, certified_by, \
  reason_code, reason_note, drain, legacy_top_ups, notices_expected, notice_set_digest, \
  notice_evidence_digest, notice_evidence_reference) \
VALUES (gen_random_uuid(), 'CERTIFIED', 2, now(), 'ops-admin', 'OTHER', 'Every old top-up is settled.', \
  '{}', 3, 0, repeat('0', 64), repeat('0', 64), 'an issue')";
const THE_WAIT_ENDS_WITHIN: Duration = Duration::from_secs(4);

struct Trace {
    what: &'static str,
    made_by: &'static str,
    gone_by: &'static str,
}

const OF_AN_OLD_TOP_UP: [Trace; 14] = [
    Trace {
        what: "a top-up whose saga was forgotten",
        made_by: "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                  VALUES ('old', 1, 'INCREASE', 1000, 'SUCCEEDED', now())",
        gone_by: "DELETE FROM wallet_change",
    },
    Trace {
        what: "a top-up that failed without an account",
        made_by: "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                  VALUES ('old', 1, 'INCREASE', 1000, 'FAILED', now())",
        gone_by: "DELETE FROM wallet_change",
    },
    Trace {
        what: "a top-up whose entries were voided",
        made_by: "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
                  VALUES ('old', 1, 'INCREASE', 1000, 'VOIDED', now())",
        gone_by: "DELETE FROM wallet_change",
    },
    Trace {
        what: "a saga that ended",
        made_by: "INSERT INTO outlast_saga (kind, id, state, version, ended_at) \
                  VALUES ('recharge', 'old', '\"Recharged\"', 4, now())",
        gone_by: "DELETE FROM outlast_saga",
    },
    Trace {
        what: "a saga that runs",
        made_by: "INSERT INTO outlast_saga (kind, id, state, version) \
                  VALUES ('recharge', 'old', '\"CheckingMembership\"', 1)",
        gone_by: "DELETE FROM outlast_saga",
    },
    Trace {
        what: "a step that asks membership-service",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'old', 'check-membership', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a step that asks for the account",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'old', 'check-registered-bank-account', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a step that charges the bank",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'old', 'request-firm-banking', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a step that asks about the charge",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'old', 'inquire-firm-banking', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a step that rolls the charge back",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'old', 'rollback-firm-banking', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a notice that waits to be sent",
        made_by: "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
                  VALUES (gen_random_uuid(), 'wallet-recharged:1', 'wallet-recharged', '{}')",
        gone_by: "DELETE FROM outlast_outbox",
    },
    Trace {
        what: "a deadline of a saga",
        made_by: "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) \
                  VALUES (gen_random_uuid(), 'durably-saga:recharge', '\"old\"', now(), now())",
        gone_by: "DELETE FROM outlast_deadline",
    },
    Trace {
        what: "an approval of a resolution that was carried out",
        made_by: "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, \
                    reason, reference, detail, status, approved_at, ended_at) \
                  VALUES ('RESOLVE_RECHARGE_REVIEW', 'money:review:old', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', \
                    'r', 'c', '{}', 'CARRIED_OUT', now(), now())",
        gone_by: "DELETE FROM approval_request",
    },
    Trace {
        what: "a notice that was set aside and sent again",
        made_by: "INSERT INTO wallet_recharged_set_aside (message_id, request_id, membership_id, payload, attempts, sent_again_at) \
                  VALUES (gen_random_uuid(), 'old', '1', '{}', 3, now())",
        gone_by: "DELETE FROM wallet_recharged_set_aside",
    },
];

const OF_NO_OLD_TOP_UP: [&str; 9] = [
    "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
     VALUES ('of-wallet-service', 1, 'INCREASE', 1000, 'SUCCEEDED', now())",
    "INSERT INTO ledger_top_up_opened (request_id, opened_by) VALUES ('of-wallet-service', 'wallet-service')",
    "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
     VALUES ('a-payment', 1, 'DECREASE', 1000, 'SUCCEEDED', now())",
    "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at, refunded_request_id) \
     VALUES ('a-refund', 1, 'INCREASE', 1000, 'SUCCEEDED', now(), 'a-payment')",
    "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
     VALUES ('remittance-7-increase', 1, 'INCREASE', 1000, 'SUCCEEDED', now())",
    "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
     VALUES (gen_random_uuid(), 'of-wallet-service', 'ledger-entry-posted', '{}')",
    "INSERT INTO outlast_saga (kind, id, state, version) VALUES ('another', 'x', '\"Running\"', 1)",
    "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) \
     VALUES (gen_random_uuid(), 'another', '\"x\"', now(), now())",
    "INSERT INTO approval_request (action, subject, amount, needed, why, requested_by, reason_code, \
       reason, reference, detail, status) \
     VALUES ('ANOTHER_ACTION', 'x', 1, 'SECOND_PERSON', 'AMOUNT', 'a', 'OTHER', 'r', 'c', '{}', 'WAITING')",
];

async fn owner(postgres: &Postgres) -> PgConnection {
    PgConnection::connect(&postgres.owner_url).await.unwrap()
}

async fn of_the_release_before(postgres: &Postgres) -> PgConnection {
    let mut connection = owner(postgres).await;
    postgres
        .migrations()
        .run_to(THE_RELEASE_BEFORE, &mut connection)
        .await
        .unwrap();
    connection
}

async fn the_migration_runs(postgres: &Postgres) {
    let mut connection = owner(postgres).await;
    let mut work = connection.begin().await.unwrap();
    sqlx::raw_sql(THE_MIGRATION)
        .execute(&mut *work)
        .await
        .unwrap();
    work.commit().await.unwrap();
}

async fn kept(connection: &mut PgConnection) -> String {
    sqlx::query_scalar(KEPT)
        .fetch_one(connection)
        .await
        .unwrap()
}

async fn born(connection: &mut PgConnection) -> bool {
    let rows: i64 = sqlx::query_scalar(BORN)
        .fetch_one(connection)
        .await
        .unwrap();
    rows == 1
}

async fn it_starts_on(pool: &PgPool) -> Result<(), String> {
    let (drain, retired) = legacy_top_up_work(pool).await.unwrap();
    starts_after_the_old_top_ups(drain, retired)
}

fn names_the_retirement_of_the_release_before(refusal: &str) {
    for said in [
        OLD_TOP_UPS_NOT_RETIRED,
        "Nothing was changed",
        "money-service 0.21.0",
        RETIREMENT_OF_THE_RELEASE_BEFORE,
    ] {
        assert!(refusal.contains(said), "{said}: {refusal}");
    }
}

async fn left_as_it_is_and_not_started_on(money: &Money, what: &str, says: &str) {
    let mut connection = owner(&money.postgres).await;
    let before = kept(&mut connection).await;

    the_migration_runs(&money.postgres).await;

    assert_eq!(kept(&mut connection).await, before, "{what}");
    assert!(!born(&mut connection).await, "{what}");
    let refusal = it_starts_on(money.database.pool()).await.unwrap_err();
    names_the_retirement_of_the_release_before(&refusal);
    assert!(refusal.contains(says), "{what}: {refusal}");
    assert_eq!(kept(&mut connection).await, before, "{what}");
}

async fn old_top_ups_read_by_wallet_service(money: &Money) -> Value {
    let request = money
        .client()
        .get(format!("{}/money/old-top-ups?size=1", money.service))
        .header("x-jaypay-service", "wallet-service");
    let (status, page) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    page
}

async fn retirement_read_by_staff(money: &Money) -> Value {
    let request = money
        .client()
        .get(format!("{}/money/top-up-retirement", money.service))
        .header("x-jaypay-staff", "ops-admin");
    let (status, state) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{state}");
    state
}

async fn credited_by_wallet_service(money: &Money, member: &str) -> String {
    let id = new_request_id();
    let request = money
        .client()
        .post(format!("{}/ledger/top-ups/{id}/credit", money.service))
        .header("x-jaypay-service", "wallet-service")
        .header("content-type", "application/json")
        .body(json!({"membershipId": member, "amount": 700}).to_string());
    let (status, body) = money.send(request).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "SUCCEEDED", "{body}");
    id
}

#[test]
fn the_migration_names_what_the_drain_counts_as_work_of_an_old_top_up() {
    let quoted = |name: &str| format!("'{name}'");
    for kind in STEPS {
        assert!(THE_MIGRATION.contains(&quoted(kind)), "{kind}");
    }
    for name in [Recharge::KIND, WALLET_RECHARGED, TIMEOUT, RESOLVE_REVIEW] {
        assert!(THE_MIGRATION.contains(&quoted(name)), "{name}");
    }
    assert!(THE_MIGRATION.contains(&quoted(&LegacyNotices::of(Vec::new()).digest)));
    assert!(THE_MIGRATION.contains(&format!("'version', {DRAIN_VERSION},")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_nobody_used_is_born_with_the_old_top_ups_retired() {
    let money = Money::start_as_the_database_was_born().await;
    let mut connection = owner(&money.postgres).await;

    assert!(born(&mut connection).await);
    let (closed_by, drain_version, legacy, notices, set, evidence): (
        String,
        i32,
        i64,
        i64,
        String,
        String,
    ) = sqlx::query_as(
        "SELECT admission.closed_by, retirement.drain_version, retirement.legacy_top_ups, \
           retirement.notices_expected, retirement.notice_set_digest, retirement.notice_evidence_digest \
         FROM top_up_retirement retirement, top_up_admission admission",
    )
    .fetch_one(&mut connection)
    .await
    .unwrap();
    assert_eq!(closed_by, "money-service");
    assert_eq!(i64::from(drain_version), i64::from(DRAIN_VERSION));
    assert_eq!((legacy, notices), (0, 0));
    let of_no_notice = LegacyNotices::of(Vec::new()).digest;
    assert_eq!((set, evidence), (of_no_notice.clone(), of_no_notice));
    assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));

    let state = retirement_read_by_staff(&money).await;
    assert_eq!(state["retired"], true, "{state}");
    assert_eq!(state["safeNow"], true, "{state}");
    assert_eq!(state["record"]["method"], "FRESH_INSTALL", "{state}");
    assert_eq!(state["record"]["legacyTopUps"], 0, "{state}");
    let page = old_top_ups_read_by_wallet_service(&money).await;
    assert_eq!(page["startsTopUps"], false, "{page}");
    assert_eq!(page["drain"]["drained"], true, "{page}");
    assert_eq!(
        page["drain"]["retirementId"], state["record"]["retirementId"],
        "{page}"
    );
    assert_eq!(page["drain"]["legacyTopUps"], 0, "{page}");
    assert_eq!(page["topUps"], json!([]), "{page}");

    let member = money.member_with_balance(0).await;
    let new = new_request_id();
    let (status, refused) = money
        .post_json("/money/increase-eda", &change_body(&new, &member, "1000"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "TOP_UPS_MOVED", "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_release_before_that_started_no_top_up_is_born_by_the_migration() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    assert_eq!(
        kept(&mut connection).await,
        r#"[{"closed_at": null, "closed_by": null, "the_only_row": true}, null]"#
    );
    for used in OF_NO_OLD_TOP_UP {
        sqlx::raw_sql(used).execute(&mut connection).await.unwrap();
    }

    postgres.migrations().run(&mut connection).await.unwrap();

    assert!(born(&mut connection).await);
    let pool = postgres.owner().await.pool().clone();
    assert_eq!(it_starts_on(&pool).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_release_before_is_left_as_it_is_for_every_trace_of_an_old_top_up() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    let before = kept(&mut connection).await;
    let pool = postgres.owner().await.pool().clone();
    let mut retired_beside = Vec::new();

    for trace in &OF_AN_OLD_TOP_UP {
        sqlx::raw_sql(trace.made_by)
            .execute(&mut connection)
            .await
            .unwrap();

        the_migration_runs(&postgres).await;

        if kept(&mut connection).await == before {
            let refusal = it_starts_on(&pool).await.unwrap_err();
            names_the_retirement_of_the_release_before(&refusal);
        } else {
            retired_beside.push(trace.what);
            postgres.before_its_top_ups_were_retired().await;
        }
        sqlx::raw_sql(trace.gone_by)
            .execute(&mut connection)
            .await
            .unwrap();
    }

    assert_eq!(retired_beside, Vec::<&str>::new());
    postgres.migrations().run(&mut connection).await.unwrap();
    assert!(born(&mut connection).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_that_is_kept_beside_an_open_admission_is_left_as_it_is() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    sqlx::raw_sql(A_RETIREMENT_BESIDE_AN_OPEN_ADMISSION)
        .execute(&mut connection)
        .await
        .unwrap();
    let before = kept(&mut connection).await;

    postgres.migrations().run(&mut connection).await.unwrap();

    assert_eq!(kept(&mut connection).await, before);
    let pool = postgres.owner().await.pool().clone();
    let refusal = it_starts_on(&pool).await.unwrap_err();
    assert!(
        refusal.contains(OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT),
        "{refusal}"
    );
    assert!(refusal.contains("starts_top_ups 1"), "{refusal}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_whose_top_ups_were_closed_and_not_retired_is_left_to_the_person_who_closed_them()
 {
    let money = Money::start_after_the_handover().await;

    left_as_it_is_and_not_started_on(&money, "closed and not retired", "Left of them: no work")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_that_still_starts_top_ups_is_not_started_on() {
    let money = Money::start().await;

    let refusal = it_starts_on(money.database.pool()).await.unwrap_err();

    names_the_retirement_of_the_release_before(&refusal);
    assert!(refusal.contains("starts_top_ups 1"), "{refusal}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_with_an_old_top_up_is_left_as_it_is_and_not_started_on_however_the_top_up_ended()
 {
    for ended in Left::ENDED {
        let money = Money::start().await;
        let member = money.member_with_balance(0).await;
        old_top_ups::left(&money, &member, 700, ended).await;

        left_as_it_is_and_not_started_on(&money, ended.status(), "starts_top_ups 1").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_with_an_old_top_up_whose_saga_was_forgotten_is_left_as_it_is_and_not_started_on()
 {
    for ended in Left::ENDED {
        let money = Money::start().await;
        let member = money.member_with_balance(0).await;
        old_top_ups::forgotten(&money, &member, 700, ended).await;

        left_as_it_is_and_not_started_on(&money, ended.status(), "starts_top_ups 1").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_with_a_top_up_that_still_runs_is_left_as_it_is_and_not_started_on() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    old_top_ups::left(&money, &member, 700, Left::Running).await;

    left_as_it_is_and_not_started_on(&money, "running", "running 1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unfinished_old_top_up_is_found_also_when_its_id_reads_as_one_of_a_remittance() {
    for (left, says) in [
        (Left::Running, "unsettled 1"),
        (Left::RefundUnconfirmed, "in_review 1"),
        (Left::ChargeRefusedButMoved, "in_review 1"),
    ] {
        let money = Money::start().await;
        let member = money.member_with_balance(0).await;
        let request_id = format!("remittance-{}", new_request_id());
        old_top_ups::left_as(&money, &request_id, &member, 700, left).await;
        money.execute("DELETE FROM outlast_saga").await;

        left_as_it_is_and_not_started_on(&money, left.status(), says).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn money_still_held_for_an_ended_top_up_is_found_also_when_its_id_reads_as_one_of_a_remittance()
 {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    let request_id = format!("remittance-{}", new_request_id());
    old_top_ups::left_as(&money, &request_id, &member, 700, Left::RefundUnconfirmed).await;
    money.execute("DELETE FROM outlast_saga").await;
    money
        .execute("UPDATE wallet_change SET status = 'FAILED', review_needed_at = NULL WHERE status = 'ROLLBACK_UNCONFIRMED'")
        .await;

    left_as_it_is_and_not_started_on(&money, "held", "held 1").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_whose_old_top_ups_a_person_retired_keeps_that_retirement_and_is_started_on() {
    let money = Money::start_after_the_handover().await;
    let member = money.member_with_balance(0).await;
    old_top_ups::forgotten(&money, &member, 700, Left::Credited).await;
    old_top_ups::left(&money, &member, 700, Left::RolledBack).await;
    old_top_ups::left(&money, &member, 700, Left::FailedWithoutAnAccount).await;
    money.execute(A_PERSON_RETIRED_THEM).await;
    let mut connection = owner(&money.postgres).await;
    let before = kept(&mut connection).await;

    the_migration_runs(&money.postgres).await;

    assert_eq!(kept(&mut connection).await, before);
    assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_database_in_which_work_of_an_old_top_up_is_there_again_is_not_started_on() {
    for (found_again, counted) in [
        (Left::Running, "running 1"),
        (Left::RefundUnconfirmed, "in_review 1"),
        (Left::ChargeRefusedButMoved, "in_review 1"),
    ] {
        let money = Money::start_as_the_database_was_born().await;
        let member = money.member_with_balance(0).await;
        assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));
        old_top_ups::left(&money, &member, 700, found_again).await;
        let mut connection = owner(&money.postgres).await;
        let before = kept(&mut connection).await;

        let refusal = it_starts_on(money.database.pool()).await.unwrap_err();

        for said in [
            OLD_TOP_UP_WORK_AFTER_THE_RETIREMENT,
            counted,
            "Nothing was changed",
            RETIREMENT_OF_THE_RELEASE_BEFORE,
        ] {
            assert!(refusal.contains(said), "{said}: {refusal}");
        }
        assert!(!refusal.contains(OLD_TOP_UPS_NOT_RETIRED), "{refusal}");
        assert_eq!(kept(&mut connection).await, before);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retired_database_is_started_on_beside_the_top_ups_of_wallet_service_and_other_work() {
    let money = Money::start_as_the_database_was_born().await;
    let member = money.member_with_balance(5000).await;
    credited_by_wallet_service(&money, &member).await;
    for (step, held) in [("hold", Some("REFUSED_CHARGE")), ("void", None)] {
        let request = money
            .client()
            .post(format!(
                "{}/ledger/top-ups/{}/{step}",
                money.service,
                new_request_id()
            ))
            .header("x-jaypay-service", "wallet-service")
            .json(&json!({"membershipId": member, "amount": 700, "held": held}));
        let (status, body) = money.send(request).await;
        assert_eq!(status, StatusCode::OK, "{step} {body}");
    }
    let remitted = change_body(
        &format!("remittance-{}-increase", new_request_id()),
        &member,
        "300",
    );
    let (status, body) = money.post_json("/money/increase", &remitted).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for used in [
        "INSERT INTO outlast_outbox (message_id, key, kind, payload) \
         VALUES (gen_random_uuid(), 'x', 'a-kind-of-a-later-release', '{}')",
        "INSERT INTO outlast_deadline (id, kind, payload, due_at, first_due_at) \
         VALUES (gen_random_uuid(), 'a-kind-of-a-later-release', '\"x\"', now(), now())",
    ] {
        money.execute(used).await;
    }

    assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_that_holds_only_top_ups_of_wallet_service_is_born_by_the_migration() {
    let money = Money::start().await;
    let member = money.member_with_balance(0).await;
    credited_by_wallet_service(&money, &member).await;
    let mut connection = owner(&money.postgres).await;
    assert!(!born(&mut connection).await);

    the_migration_runs(&money.postgres).await;

    assert!(born(&mut connection).await);
    assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_migration_waits_for_a_top_up_that_is_being_started_and_leaves_the_database_as_it_is() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    let before = kept(&mut connection).await;
    let mut starting = owner(&postgres).await;
    let mut started = starting.begin().await.unwrap();
    for statement in [
        "SELECT closed_at IS NULL FROM top_up_admission FOR SHARE",
        "INSERT INTO wallet_change (request_id, membership_id, change_type, amount, status, requested_at) \
         VALUES ('being-started', 1, 'INCREASE', 1000, 'PENDING', now())",
        "INSERT INTO outlast_saga (kind, id, state, version) \
         VALUES ('recharge', 'being-started', '\"CheckingMembership\"', 1)",
    ] {
        sqlx::raw_sql(statement)
            .execute(&mut *started)
            .await
            .unwrap();
    }
    let migrations = postgres.migrations();
    let mut migrator = owner(&postgres).await;
    let ended = AtomicBool::new(false);
    let migration = async {
        migrations.run(&mut migrator).await.unwrap();
        ended.store(true, Ordering::SeqCst);
    };
    let committed = async {
        let asked = Instant::now();
        while sqlx::query_scalar::<_, i64>(WAITS_FOR_THE_ADMISSION)
            .fetch_one(&mut connection)
            .await
            .unwrap()
            == 0
        {
            assert!(
                !ended.load(Ordering::SeqCst),
                "the migration did not wait for the top-up that was being started"
            );
            assert!(
                asked.elapsed() < THE_WAIT_ENDS_WITHIN,
                "the migration never asked for the row of the admission"
            );
            sleep(Duration::from_millis(20)).await;
        }
        started.commit().await.unwrap();
    };

    tokio::join!(migration, committed);

    assert_eq!(kept(&mut connection).await, before);
    assert!(!born(&mut connection).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_top_up_that_reaches_the_release_before_while_the_migration_runs_is_not_started() {
    let banking = Banking::default();
    let money = Money::start_recharging(&banking, support::TEST_TIMEOUT).await;
    let member = money.member_with_balance(0).await;
    let new = new_request_id();
    let mut migrator = owner(&money.postgres).await;
    sqlx::raw_sql("BEGIN").execute(&mut migrator).await.unwrap();
    sqlx::raw_sql(THE_MIGRATION)
        .execute(&mut migrator)
        .await
        .unwrap();

    let racing = tokio::spawn({
        let request = money
            .client()
            .post(format!("{}/money/increase-eda", money.service))
            .header("content-type", "application/json")
            .body(change_body(&new, &member, "1000"));
        async move { request.send().await.unwrap() }
    });
    let mut connection = owner(&money.postgres).await;
    let asked = Instant::now();
    while sqlx::query_scalar::<_, i64>(WAITS_FOR_THE_ADMISSION)
        .fetch_one(&mut connection)
        .await
        .unwrap()
        == 0
    {
        assert!(
            asked.elapsed() < THE_WAIT_ENDS_WITHIN,
            "the top-up never asked for the row of the admission"
        );
        sleep(Duration::from_millis(20)).await;
    }
    sqlx::raw_sql("COMMIT")
        .execute(&mut migrator)
        .await
        .unwrap();
    let answered = racing.await.unwrap();

    assert_eq!(answered.status(), StatusCode::CONFLICT);
    let refused: Value = answered.json().await.unwrap();
    assert_eq!(refused["error"], "TOP_UPS_MOVED", "{refused}");
    assert_eq!(banking.charges(), 0);
    assert!(born(&mut connection).await);
    assert_eq!(it_starts_on(money.database.pool()).await, Ok(()));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_migrate_at_once_leave_one_retirement_and_both_start_on_it() {
    let postgres = Postgres::start_unmigrated().await;
    let mut connection = of_the_release_before(&postgres).await;
    let migrations = postgres.migrations();
    let mut one = owner(&postgres).await;
    let mut other = owner(&postgres).await;

    let (first, second) = tokio::join!(migrations.run(&mut one), migrations.run(&mut other));

    first.unwrap();
    second.unwrap();
    assert!(born(&mut connection).await);
    let retirements: i64 = sqlx::query_scalar("SELECT count(*) FROM top_up_retirement")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(retirements, 1);
    let pool = postgres.owner().await.pool().clone();
    let (first, second) = tokio::join!(it_starts_on(&pool), it_starts_on(&pool));
    assert_eq!((first, second), (Ok(()), Ok(())));
}
