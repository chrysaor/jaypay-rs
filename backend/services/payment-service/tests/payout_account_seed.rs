mod support;

use payment_service::Policy;
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{Payment, Postgres, business_number};

const SEED: &str = "/payment/payout-accounts/seed";
const RUN: &str = "0198f6a0-0000-7000-8000-000000000011";
const ANOTHER_RUN: &str = "0198f6a0-0000-7000-8000-000000000012";

type Kept = (i64, Option<i64>, String, Option<String>, Option<String>);

async fn designating() -> Payment {
    let mut policy = Policy::default();
    policy.payouts.designate_first_accounts = true;
    Payment::start_with(Postgres::start().await, policy).await
}

fn reasons(run: &str) -> Value {
    json!({
        "runId": run,
        "reasonCode": "SYSTEM_FAULT",
        "reason": "The old sender is replaced by the batches",
        "reference": "CUTOVER-1073",
    })
}

fn asking(instance: &str, query: &str, staff: &str, role: &str) -> reqwest::RequestBuilder {
    reqwest::Client::new()
        .post(format!("{instance}{SEED}{query}"))
        .header("x-jaypay-staff", staff)
        .header("x-jaypay-staff-roles", role)
        .header("x-jaypay-staff-groups", "finance")
}

async fn seed_at(service: &Payment, instance: &str, query: &str, run: &str) -> (StatusCode, Value) {
    service
        .send_once(asking(instance, query, "admin-kim", "settlement-admin").json(&reasons(run)))
        .await
}

async fn seed(service: &Payment, query: &str) -> (StatusCode, Value) {
    seed_at(service, &service.service, query, RUN).await
}

async fn kept(service: &Payment) -> Vec<Kept> {
    sqlx::query_as(
        "SELECT merchant_id, account_registration, source, outcome, last_answer \
         FROM first_payout_account ORDER BY merchant_id",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap()
}

fn fixed(merchant: &str, registration: i64) -> Kept {
    (
        merchant.parse().unwrap(),
        Some(registration),
        "SEED".to_owned(),
        None,
        None,
    )
}

fn registration_two(registration: &mut Value) {
    registration["registeredBankAccountId"] = json!("2");
}

async fn merchant_of_before(service: &Payment) -> String {
    let member = service.jaypay.corporate_member();
    service
        .jaypay
        .registers_account(&member, "Shinhan", &format!("110-{member}"));
    sqlx::query(
        "INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
         VALUES ($1, 250, 'ACTIVE')",
    )
    .bind(member.parse::<i64>().unwrap())
    .execute(service.database.pool())
    .await
    .unwrap();
    member
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seed_fixes_the_funding_registration_of_each_admitted_merchant_once() {
    let service = Payment::start().await;
    let one = service.merchant().await;
    let two = service.merchant().await;
    let three = service.merchant().await;
    let seeding = service.another_instance_that_seeds().await;

    let (status, first) = seed_at(&service, &seeding, "?size=2", RUN).await;

    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(
        first,
        json!({
            "runId": RUN, "fixed": 2, "refused": {}, "skipped": 0, "notedBefore": 0,
            "nextAfter": two,
        })
    );
    let (_, rest) = seed_at(&service, &seeding, &format!("?size=2&after={two}"), RUN).await;
    assert_eq!(
        rest,
        json!({
            "runId": RUN, "fixed": 1, "refused": {}, "skipped": 0, "notedBefore": 0,
            "nextAfter": null,
        })
    );
    assert_eq!(
        kept(&service).await,
        [fixed(&one, 1), fixed(&two, 1), fixed(&three, 1)]
    );
    let by: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT seed_run::text, staff, reason_code, reason, reference FROM first_payout_account",
    )
    .fetch_all(service.database.pool())
    .await
    .unwrap();
    assert_eq!(by.len(), 3);
    for row in by {
        assert_eq!(
            row,
            (
                RUN.to_owned(),
                "admin-kim".to_owned(),
                "SYSTEM_FAULT".to_owned(),
                "The old sender is replaced by the batches".to_owned(),
                Some("CUTOVER-1073".to_owned()),
            )
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_hands_a_seeded_account_over_by_its_registration_and_as_a_seed() {
    let service = designating().await;
    let merchant = service.merchant().await;
    sqlx::query("DELETE FROM first_payout_account")
        .execute(service.database.pool())
        .await
        .unwrap();
    seed(&service, "").await;
    sqlx::query(
        "INSERT INTO scheduled_job_run (job_name, slot_start, started_by) \
         VALUES ('designate-first-payout-accounts', clock_timestamp(), 'TIMER')",
    )
    .execute(service.database.pool())
    .await
    .unwrap();

    assert!(service.first_payout_accounts("one").turn().await.unwrap());

    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.designations_asked.clone()),
        [(
            merchant.clone(),
            json!({
                "accountRegistration": "1",
                "holderBusinessNumber": business_number(merchant.parse().unwrap()),
                "source": "SEED",
            })
        )]
    );
    assert_eq!(kept(&service).await[0].3.as_deref(), Some("DESIGNATED"));
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_that_seed_at_once_leave_one_row_for_a_merchant() {
    let service = Payment::start().await;
    let mut merchants = Vec::new();
    for _ in 0..6 {
        merchants.push(service.merchant().await);
    }
    let one = service.another_instance_that_seeds().await;
    let other = service.another_instance_that_seeds().await;

    let ((first, said), (second, said_too)) = tokio::join!(
        seed_at(&service, &one, "", RUN),
        seed_at(&service, &other, "", ANOTHER_RUN),
    );

    assert_eq!(first, StatusCode::OK, "{said}");
    assert_eq!(second, StatusCode::OK, "{said_too}");
    assert_eq!(
        said["fixed"].as_i64().unwrap() + said_too["fixed"].as_i64().unwrap(),
        6
    );
    assert_eq!(
        said["notedBefore"].as_i64().unwrap() + said_too["notedBefore"].as_i64().unwrap(),
        6
    );
    let rows = kept(&service).await;
    assert_eq!(
        rows,
        merchants
            .iter()
            .map(|merchant| fixed(merchant, 1))
            .collect::<Vec<_>>()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_funding_account_that_changes_while_two_instances_seed_leaves_the_registration_written_first()
 {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let one = service.another_instance_that_seeds().await;
    let other = service.another_instance_that_seeds().await;
    service.jaypay.with(|ledger| {
        ledger.account_slow.insert(merchant.clone());
        ledger.change_registration = Some(registration_two);
    });
    let slow = tokio::spawn({
        let request = asking(&one, "", "admin-kim", "settlement-admin").json(&reasons(RUN));
        async move { request.send().await.unwrap().status() }
    });
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    service.jaypay.with(|ledger| {
        ledger.account_slow.clear();
        ledger.change_registration = None;
    });

    let (status, quick) = seed_at(&service, &other, "", ANOTHER_RUN).await;

    assert_eq!(status, StatusCode::OK, "{quick}");
    assert_eq!(slow.await.unwrap(), StatusCode::OK);
    assert_eq!(kept(&service).await, [fixed(&merchant, 1)]);
    let run: String = sqlx::query_scalar("SELECT seed_run::text FROM first_payout_account")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(run, ANOTHER_RUN);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_seed_that_is_sent_again_changes_no_row() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let seeding = service.another_instance_that_seeds().await;
    seed_at(&service, &seeding, "", RUN).await;
    service
        .jaypay
        .with(|ledger| ledger.change_registration = Some(registration_two));

    let (status, again) = seed_at(&service, &seeding, "", ANOTHER_RUN).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        again,
        json!({
            "runId": ANOTHER_RUN, "fixed": 0, "refused": {}, "skipped": 0, "notedBefore": 1,
            "nextAfter": null,
        })
    );
    assert_eq!(kept(&service).await, [fixed(&merchant, 1)]);
    let run: String = sqlx::query_scalar("SELECT seed_run::text FROM first_payout_account")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(run, RUN);
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.len()),
        1,
        "a merchant that has a row is not asked about again"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_without_a_funding_account_is_refused_with_its_reason_and_no_registration() {
    let service = Payment::start().await;
    let lost = service.merchant_whose_account_banking_lost().await;
    let unlinked = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.invalid_accounts.insert(unlinked.clone()));
    let seeding = service.another_instance_that_seeds().await;

    let (status, answer) = seed_at(&service, &seeding, "", RUN).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "runId": RUN, "fixed": 0, "refused": { "NO_FUNDING_ACCOUNT": 2 }, "skipped": 0,
            "notedBefore": 0, "nextAfter": null,
        })
    );
    let refused = |merchant: &str| -> Kept {
        (
            merchant.parse().unwrap(),
            None,
            "SEED".to_owned(),
            Some("REFUSED".to_owned()),
            Some("NO_FUNDING_ACCOUNT".to_owned()),
        )
    };
    assert_eq!(kept(&service).await, [refused(&lost), refused(&unlinked)]);
    let concluded: i64 = service
        .count("SELECT count(*) FROM first_payout_account WHERE concluded_at IS NOT NULL AND asked_times = 0")
        .await;
    assert_eq!(concluded, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_the_seed_found_no_funding_account_of_names_its_first_payout_account() {
    let service = Payment::start().await;
    let taken = service.merchant_whose_account_banking_lost().await;
    let had_another = service.merchant_whose_account_banking_lost().await;
    let seeding = service.another_instance_that_seeds().await;
    seed_at(&service, &seeding, "", RUN).await;
    let account = |merchant: &str| {
        json!({
            "merchantId": merchant, "accountId": "5", "revision": 1,
            "bankCode": "088", "bankName": "Shinhan Bank",
            "bankAccountNumber": "****3444", "source": "MERCHANT",
            "designatedAt": "2027-01-04T01:00:00Z", "eligibleAt": "2027-01-06T00:00:00Z",
        })
    };

    for (merchant, status, answer) in [
        (&taken, StatusCode::OK, account(&taken)),
        (
            &had_another,
            StatusCode::CONFLICT,
            json!({
                "error": "PAYOUT_ACCOUNT_CHANGED", "message": "Another account is kept.",
                "payoutAccount": account(&had_another),
            }),
        ),
    ] {
        service.jaypay.with(|ledger| {
            ledger
                .designation_answers
                .push_back((status.as_u16(), answer));
        });
        let (answered, told) = service
            .send_once(
                reqwest::Client::new()
                    .put(format!(
                        "{}/merchants/{merchant}/payout-account",
                        service.service
                    ))
                    .header("x-jaypay-customer-site", "1")
                    .header("x-jaypay-service-proof", "PROVEN")
                    .header("x-jaypay-member-id", merchant)
                    .json(&json!({
                        "bankCode": "088", "bankAccountNumber": "110-222-333444",
                    })),
            )
            .await;
        assert_eq!(answered, status, "{told}");
    }

    let named = |merchant: &str| -> Kept {
        (
            merchant.parse().unwrap(),
            None,
            "SEED".to_owned(),
            Some("DESIGNATED".to_owned()),
            Some("NO_FUNDING_ACCOUNT".to_owned()),
        )
    };
    assert_eq!(kept(&service).await, [named(&taken), named(&had_another)]);
    let refused = sqlx::query("UPDATE first_payout_account SET merchant_named_at = NULL")
        .execute(service.database.pool())
        .await
        .unwrap_err();
    assert_eq!(
        refused.as_database_error().unwrap().constraint(),
        Some("first_payout_account_names_an_account_or_is_refused")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_banking_does_not_answer_about_is_skipped_and_gets_no_row() {
    let service = Payment::start().await;
    let failing = service.merchant().await;
    let unreadable = service.merchant().await;
    let without_an_account = service.merchant().await;
    let answered = service.merchant().await;
    let seeding = service.another_instance_that_seeds().await;
    service.jaypay.with(|ledger| {
        ledger.account_failing.insert(failing.clone(), 500);
        ledger.account_unreadable.insert(unreadable.clone());
    });
    service.jaypay.with(|ledger| {
        ledger.accounts.remove(&without_an_account);
    });
    service.jaypay.with(|ledger| {
        ledger
            .account_failing
            .insert(without_an_account.clone(), 503)
    });

    let (status, answer) = seed_at(&service, &seeding, "", RUN).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({
            "runId": RUN, "fixed": 1, "refused": {}, "skipped": 3, "notedBefore": 0,
            "nextAfter": null,
        })
    );
    assert_eq!(kept(&service).await, [fixed(&answered, 1)]);

    service.jaypay.with(|ledger| {
        ledger.account_failing.clear();
        ledger.account_unreadable.clear();
    });
    let (_, again) = seed_at(&service, &seeding, "", RUN).await;

    assert_eq!(again["fixed"], 2);
    assert_eq!(again["refused"], json!({ "NO_FUNDING_ACCOUNT": 1 }));
    assert_eq!(again["notedBefore"], 1);
    assert_eq!(kept(&service).await.len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_funding_account_that_changes_after_a_refusal_designates_nothing() {
    let service = designating().await;
    let merchant = service.merchant().await;
    sqlx::query("DELETE FROM first_payout_account")
        .execute(service.database.pool())
        .await
        .unwrap();
    service
        .jaypay
        .with(|ledger| ledger.accounts.remove(&merchant));
    seed(&service, "").await;

    service
        .jaypay
        .registers_account(&merchant, "Shinhan", "110-777");
    let (status, again) = seed(&service, "").await;
    sqlx::query(
        "INSERT INTO scheduled_job_run (job_name, slot_start, started_by) \
         VALUES ('designate-first-payout-accounts', clock_timestamp(), 'TIMER')",
    )
    .execute(service.database.pool())
    .await
    .unwrap();
    service.first_payout_accounts("one").turn().await.unwrap();

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["notedBefore"], 1);
    assert_eq!(
        kept(&service).await,
        [(
            merchant.parse().unwrap(),
            None,
            "SEED".to_owned(),
            Some("REFUSED".to_owned()),
            Some("NO_FUNDING_ACCOUNT".to_owned()),
        )]
    );
    assert_eq!(
        service
            .jaypay
            .with(|ledger| ledger.designations_asked.len()),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_that_was_never_admitted_is_not_seeded() {
    let service = Payment::start().await;
    let of_before = merchant_of_before(&service).await;
    let admitted = service.merchant().await;
    let seeding = service.another_instance_that_seeds().await;

    let (status, answer) = seed_at(&service, &seeding, "", RUN).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["fixed"], 1);
    assert_eq!(kept(&service).await, [fixed(&admitted, 1)]);
    assert!(
        !service
            .jaypay
            .with(|ledger| ledger.account_lookups.contains(&of_before))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admission_while_a_seed_runs_leaves_one_row_with_one_source() {
    let service = designating().await;
    let mut before = Vec::new();
    for _ in 0..3 {
        before.push(service.merchant().await);
    }
    sqlx::query("DELETE FROM first_payout_account")
        .execute(service.database.pool())
        .await
        .unwrap();

    let (seeded, admitted) = tokio::join!(seed(&service, ""), async {
        let mut admitted = Vec::new();
        for _ in 0..3 {
            admitted.push(service.merchant().await);
        }
        admitted
    });
    let (status, again) = seed(&service, "").await;

    assert_eq!(seeded.0, StatusCode::OK, "{}", seeded.1);
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["fixed"], 0);
    assert_eq!(again["notedBefore"], 6);
    let rows = kept(&service).await;
    assert_eq!(rows.len(), 6);
    for row in &rows {
        let merchant = row.0.to_string();
        let source = if admitted.contains(&merchant) {
            "ADMISSION"
        } else {
            "SEED"
        };
        assert_eq!((row.1, row.2.as_str()), (Some(1), source), "{merchant}");
        assert!(before.contains(&merchant) || admitted.contains(&merchant));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merchant_an_instance_that_is_switched_off_admitted_is_seeded_by_the_next_seed() {
    let service = Payment::start().await;
    let seeding = service.another_instance_that_seeds().await;
    let first = service.merchant().await;
    seed_at(&service, &seeding, "", RUN).await;

    let late = service.merchant().await;
    let without_a_row: i64 = service
        .count(
            "SELECT count(*) FROM merchant_admission \
             WHERE NOT EXISTS (SELECT 1 FROM first_payout_account noted \
                               WHERE noted.merchant_id = merchant_admission.merchant_id)",
        )
        .await;
    let (status, again) = seed_at(&service, &seeding, "", RUN).await;

    assert_eq!(without_a_row, 1);
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(
        (&again["fixed"], &again["notedBefore"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(kept(&service).await, [fixed(&first, 1), fixed(&late, 1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_instance_that_is_switched_off_seeds_nothing() {
    let service = Payment::start().await;
    service.merchant().await;

    let (status, answer) = seed(&service, "").await;

    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "PAYOUT_ACCOUNT_SEED_SWITCHED_OFF");
    assert_eq!(kept(&service).await, []);
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.len()),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_admin_with_a_run_and_a_reason_seeds() {
    let service = designating().await;
    service.merchant().await;
    sqlx::query("DELETE FROM first_payout_account")
        .execute(service.database.pool())
        .await
        .unwrap();
    let at = service.service.clone();
    let refused = [
        (
            asking(&at, "", "manager-lee", "settlement-manager").json(&reasons(RUN)),
            StatusCode::FORBIDDEN,
            "PAYOUT_ACCOUNT_SEED_NEEDS_AN_ADMIN",
        ),
        (
            reqwest::Client::new()
                .post(format!("{at}{SEED}"))
                .header("x-jaypay-service", "settlement-service")
                .json(&reasons(RUN)),
            StatusCode::FORBIDDEN,
            "PAYOUT_ACCOUNT_SEED_NEEDS_AN_ADMIN",
        ),
        (
            asking(&at, "", "admin-kim", "settlement-admin").json(&json!({
                "runId": "the first", "reasonCode": "SYSTEM_FAULT", "reason": "The cutover",
            })),
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
        ),
        (
            asking(&at, "", "admin-kim", "settlement-admin")
                .json(&reasons("00000000-0000-0000-0000-000000000000")),
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
        ),
        (
            asking(&at, "", "admin-kim", "settlement-admin").json(&json!({ "runId": RUN })),
            StatusCode::BAD_REQUEST,
            "REVIEW_REASON_REQUIRED",
        ),
        (
            asking(&at, "?size=0", "admin-kim", "settlement-admin").json(&reasons(RUN)),
            StatusCode::BAD_REQUEST,
            "INVALID_QUEUE_PAGE",
        ),
    ];

    for (request, status, error) in refused {
        let (answered, answer) = service.send_once(request).await;
        assert_eq!((answered, answer["error"].as_str()), (status, Some(error)));
    }

    assert_eq!(kept(&service).await, []);
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_lookups.len()),
        0
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_of_a_seed_without_its_staff_member_or_of_an_admission_without_an_account_is_not_stored()
 {
    let service = Payment::start().await;
    let merchant: i64 = service.merchant().await.parse().unwrap();
    let pool = service.database.pool();

    let without_staff = sqlx::query(
        "INSERT INTO first_payout_account (merchant_id, account_registration, source) \
         VALUES ($1, 1, 'SEED')",
    )
    .bind(merchant)
    .execute(pool)
    .await;
    let without_an_account = sqlx::query(
        "INSERT INTO first_payout_account (merchant_id, source) VALUES ($1, 'ADMISSION')",
    )
    .bind(merchant)
    .execute(pool)
    .await;
    let named_but_refused = sqlx::query(
        "INSERT INTO first_payout_account \
           (merchant_id, account_registration, source, outcome, last_answer, concluded_at, merchant_named_at) \
         VALUES ($1, 1, 'ADMISSION', 'REFUSED', 'BANK_NAME_NOT_LISTED', now(), now())",
    )
    .bind(merchant)
    .execute(pool)
    .await;

    for (refused, constraint) in [
        (without_staff, "first_payout_account_seed_names_its_run"),
        (
            without_an_account,
            "first_payout_account_names_an_account_or_is_refused",
        ),
        (
            named_but_refused,
            "first_payout_account_named_by_its_merchant_is_designated",
        ),
    ] {
        let failure = refused.unwrap_err();
        assert_eq!(
            failure
                .as_database_error()
                .and_then(|error| error.constraint()),
            Some(constraint)
        );
    }
}
