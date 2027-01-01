mod support;

use std::sync::Arc;

use payment_service::{
    application::{AdmissionRefused, PaymentUseCases},
    domain::{AdmissionRequest, AdmittedBy, BusinessNumber, MembershipId, RepresentativeName},
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use support::{
    Payment, admission_of, business_number, error, logged, payment, request_id, test_policy,
};
use tokio::sync::Barrier;

const STAFF: &str = "operator-kim";
const REPRESENTATIVE: &str = "Kim Representative";
const ENROLL_OF_0_22_0: &str = "WITH enrolled AS ( \
         INSERT INTO merchant (merchant_id, fee_rate_basis_points, merchant_status) \
         VALUES ($1, $2, 'ACTIVE') ON CONFLICT (merchant_id) DO NOTHING \
         RETURNING merchant_id) \
     INSERT INTO merchant_term_change \
         (merchant_id, term, value_before, value_after, reason_code, reason) \
     SELECT enrolled.merchant_id, change.term, NULL, change.value_after, 'ENROLLED', \
         'Enrolled by its first payment or checkout session at the default fee rate of payment-service' \
     FROM enrolled, unnest(ARRAY['FEE_RATE', 'STATUS'], ARRAY[$2::text, 'ACTIVE']) WITH ORDINALITY \
         AS change(term, value_after, position) \
     ORDER BY change.position";

fn member_with_an_account(service: &Payment) -> String {
    let member = service.jaypay.corporate_member();
    service
        .jaypay
        .registers_account(&member, "Shinhan", &format!("110-{member}"));
    member
}

async fn stored(service: &Payment) -> (i64, i64, i64) {
    (
        service.count("SELECT count(*) FROM merchant").await,
        service
            .count("SELECT count(*) FROM merchant_admission")
            .await,
        service
            .count("SELECT count(*) FROM merchant_term_change")
            .await,
    )
}

async fn admit_as_staff(service: &Payment, member: &str, body: Value) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .put(format!("{}/merchants/{member}/admission", service.service))
                .header("x-jaypay-staff", STAFF)
                .json(&body),
        )
        .await
}

async fn issue_key(service: &Payment, merchant: &str) -> (StatusCode, Value) {
    service
        .send(
            service.by_staff(
                service
                    .client()
                    .post(format!("{}/merchants/{merchant}/api-keys", service.service)),
            ),
        )
        .await
}

async fn open_session(service: &Payment, credential: &str) -> (StatusCode, Value) {
    service
        .send(
            service
                .client()
                .post(format!("{}/checkout/sessions", service.service))
                .header("authorization", format!("Bearer {credential}"))
                .json(&json!({
                    "orderId": format!("order-{}", request_id()),
                    "amount": 3000,
                    "orderName": "Two cups of coffee",
                    "returnUrl": "https://shop.example/orders/done"
                })),
        )
        .await
}

async fn as_0_22_0_left(service: &Payment, merchant: &str) {
    service.as_left_by_a_candidate(merchant).await;
    sqlx::query("DELETE FROM merchant_admission WHERE merchant_id = $1")
        .bind(merchant.parse::<i64>().unwrap())
        .execute(service.database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_corporate_member_that_was_not_admitted_takes_no_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let member = member_with_an_account(&service);

    let (status, answer) = service
        .post(&payment(&request_id(), &payer, &member, "1000"))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "INVALID_MERCHANT");
    assert_eq!(stored(&service).await, (0, 0, 0));
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
    assert_eq!(service.jaypay.balance(&payer), 10_000);
}

#[tokio::test]
async fn the_key_of_a_member_that_was_not_admitted_opens_no_checkout_session() {
    let service = Payment::start().await;
    let merchant = service.merchant().await;
    let (issued, key) = issue_key(&service, &merchant).await;
    assert_eq!(issued, StatusCode::OK, "{key}");
    as_0_22_0_left(&service, &merchant).await;

    let (status, answer) = open_session(&service, key["key"].as_str().unwrap()).await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "INVALID_MERCHANT");
    assert_eq!(
        service.count("SELECT count(*) FROM checkout_session").await,
        0
    );
}

#[tokio::test]
async fn a_member_that_was_not_admitted_has_no_terms_to_change_and_gets_no_key() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);

    let (changed, answer) = service
        .change_merchant(
            &format!("/merchants/{member}"),
            r#"{"feeRateBasisPoints":250,"merchantStatus":"ACTIVE"}"#,
        )
        .await;
    assert_eq!(changed, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(error(&answer), "MERCHANT_NOT_FOUND");

    let (issued, answer) = issue_key(&service, &member).await;
    assert_eq!(issued, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(error(&answer), "MERCHANT_NOT_FOUND");

    let (read, answer) = service.get(&format!("/merchants/{member}")).await;
    assert_eq!(read, StatusCode::NOT_FOUND, "{answer}");
    assert_eq!(stored(&service).await, (0, 0, 0));
    assert_eq!(
        service.count("SELECT count(*) FROM merchant_api_key").await,
        0
    );
    assert_eq!(
        service.jaypay.with(|ledger| ledger.membership_calls.len()),
        0
    );
}

#[tokio::test]
async fn a_member_is_admitted_once_its_account_is_registered_and_then_takes_a_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let member = service.jaypay.corporate_member();

    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "NO_BANK_ACCOUNT");
    assert_eq!(stored(&service).await, (0, 0, 0));

    service
        .jaypay
        .registers_account(&member, "Shinhan", "110-1");
    let (status, admitted) = service.admit(&member, admission_of(&member)).await;

    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["merchantId"], member.as_str());
    assert_eq!(admitted["feeRateBasisPoints"], 250);
    assert_eq!(admitted["merchantStatus"], "ACTIVE");
    assert_eq!(
        admitted["businessNumber"],
        business_number(member.parse().unwrap())
    );
    assert_eq!(admitted["representativeName"], REPRESENTATIVE);
    assert!(admitted["admittedAt"].is_string(), "{admitted}");
    assert_eq!(stored(&service).await, (1, 1, 2));
    let recorded: (i64, String, bool) = sqlx::query_as(
        "SELECT account_registration, admitted_by, terms_accepted_at <= now() FROM merchant_admission",
    )
    .fetch_one(service.database.pool())
    .await
    .unwrap();
    assert_eq!(recorded, (1, "MEMBER".to_owned(), true));
    assert_eq!(
        service.jaypay.with(|ledger| ledger.account_checks.clone()),
        [
            json!({"bankName": "Shinhan", "bankAccountNumber": "110-1", "holderBusinessNumber": admitted["businessNumber"]})
        ]
    );

    let asked_of_banking = service
        .jaypay
        .with(|ledger| (ledger.account_lookups.len(), ledger.account_checks.len()));
    let (paid, answer) = service
        .post(&payment(&request_id(), &payer, &member, "1000"))
        .await;
    assert_eq!(paid, StatusCode::OK, "{answer}");
    assert_eq!(answer["feeRateBasisPoints"], 250);
    assert_eq!(
        service
            .jaypay
            .with(|ledger| (ledger.account_lookups.len(), ledger.account_checks.len())),
        asked_of_banking
    );
}

#[tokio::test]
async fn nothing_is_stored_while_a_neighbour_does_not_answer_and_the_repeat_admits() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let number = format!("110-{member}");

    service
        .jaypay
        .with(|ledger| ledger.account_failing.insert(member.clone(), 503));
    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "BANK_ACCOUNT_NOT_CONFIRMED");
    service
        .jaypay
        .with(|ledger| ledger.account_failing.remove(&member));

    service
        .jaypay
        .with(|ledger| ledger.account_checks_unanswered.insert(number.clone()));
    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "BANK_ACCOUNT_NOT_CONFIRMED");
    service
        .jaypay
        .with(|ledger| ledger.account_checks_unanswered.remove(&number));

    service
        .jaypay
        .with(|ledger| ledger.membership_failing.insert(member.clone()));
    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "MEMBERSHIP_NOT_CONFIRMED");
    service
        .jaypay
        .with(|ledger| ledger.membership_failing.remove(&member));
    assert_eq!(stored(&service).await, (0, 0, 0));

    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(stored(&service).await, (1, 1, 2));
}

#[tokio::test]
async fn an_account_the_bank_refuses_admits_nobody_and_an_answer_nobody_can_read_is_no_answer() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let number = format!("110-{member}");

    for (refusal, status, code) in [
        (
            json!("NO_SUCH_ACCOUNT"),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_UNKNOWN_TO_THE_BANK",
        ),
        (
            json!("ACCOUNT_SUSPENDED"),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_SUSPENDED",
        ),
        (
            json!("HOLDER_MISMATCH"),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_HOLDER_MISMATCH",
        ),
        (
            json!("COMPANY_ACCOUNT"),
            StatusCode::BAD_REQUEST,
            "INVALID_BANK_ACCOUNT",
        ),
        (
            json!("A_CODE_OF_A_LATER_RELEASE"),
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
        ),
        (
            Value::Null,
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
        ),
    ] {
        service.jaypay.with(|ledger| {
            ledger
                .account_checks_refused
                .insert(number.clone(), refusal.clone())
        });

        let (answered, answer) = service.admit(&member, admission_of(&member)).await;

        assert_eq!(answered, status, "{refusal} {answer}");
        assert_eq!(error(&answer), code, "{refusal}");
        assert_eq!(stored(&service).await, (0, 0, 0), "{refusal}");
    }

    service.jaypay.with(|ledger| {
        ledger.account_checks_refused.clear();
        ledger.invalid_accounts.insert(member.clone());
    });
    let (answered, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(answered, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "NO_BANK_ACCOUNT");
    assert_eq!(stored(&service).await, (0, 0, 0));
}

#[tokio::test]
async fn an_account_whose_holder_was_not_compared_admits_nobody_until_the_bank_says_who_holds_it() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let number = format!("110-{member}");
    service.jaypay.with(|ledger| {
        ledger
            .account_checks_without_the_holder
            .insert(number.clone())
    });

    let (status, answer) = service.admit(&member, admission_of(&member)).await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(error(&answer), "BANK_ACCOUNT_NOT_CONFIRMED");
    assert_eq!(stored(&service).await, (0, 0, 0));
    service
        .jaypay
        .with(|ledger| ledger.account_checks_without_the_holder.clear());
    let (status, answer) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(stored(&service).await, (1, 1, 2));
}

fn asked_by(member: &str, number: &str) -> AdmissionRequest {
    AdmissionRequest {
        merchant: MembershipId::parse(member).unwrap(),
        business_number: BusinessNumber::parse(number).unwrap(),
        representative_name: RepresentativeName::parse(REPRESENTATIVE).unwrap(),
        by: AdmittedBy::Member,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_instances_that_admit_the_same_member_together_store_one_admission() {
    let service = Payment::start().await;
    let instances = [
        Arc::new(service.instance(test_policy())),
        Arc::new(service.instance(test_policy())),
    ];
    for _ in 0..4 {
        let member = member_with_an_account(&service);
        let number = business_number(member.parse().unwrap());
        let together = Arc::new(Barrier::new(2));
        let asked = instances.clone().map(|instance| {
            let (together, request) = (together.clone(), asked_by(&member, &number));
            tokio::spawn(async move {
                together.wait().await;
                instance.admit(request).await
            })
        });
        let mut admitted_at = Vec::new();
        for answer in asked {
            let standing = answer.await.unwrap().unwrap();
            assert_eq!(standing.admission.business_number.as_str(), number);
            admitted_at.push(standing.admission.admitted_at);
        }
        assert_eq!(admitted_at[0], admitted_at[1]);
        let rows: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM merchant WHERE merchant_id = $1), \
                    (SELECT count(*) FROM merchant_admission WHERE merchant_id = $1), \
                    (SELECT count(*) FROM merchant_term_change WHERE merchant_id = $1)",
        )
        .bind(member.parse::<i64>().unwrap())
        .fetch_one(service.database.pool())
        .await
        .unwrap();
        assert_eq!(rows, (1, 1, 2));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_members_that_name_one_business_number_together_admit_one() {
    let service = Payment::start().await;
    let instances = [
        Arc::new(service.instance(test_policy())),
        Arc::new(service.instance(test_policy())),
    ];
    for round in 0..4 {
        let members = [
            member_with_an_account(&service),
            member_with_an_account(&service),
        ];
        let number = business_number(700_000 + round);
        let together = Arc::new(Barrier::new(2));
        let asked: Vec<_> = instances
            .iter()
            .zip(&members)
            .map(|(instance, member)| {
                let (instance, together) = (instance.clone(), together.clone());
                let request = asked_by(member, &number);
                tokio::spawn(async move {
                    together.wait().await;
                    instance.admit(request).await
                })
            })
            .collect();
        let mut answers = Vec::new();
        for answer in asked {
            answers.push(answer.await.unwrap().map(|standing| standing.merchant.id));
        }
        let admitted: Vec<_> = answers.iter().filter_map(|a| a.as_ref().ok()).collect();
        assert_eq!(admitted.len(), 1, "{answers:?}");
        assert!(
            answers.contains(&Err(AdmissionRefused::BusinessNumberTaken)),
            "{answers:?}"
        );
        let rows: Vec<(i64,)> = sqlx::query_as(
            "SELECT merchant.merchant_id FROM merchant \
             WHERE merchant_id = ANY($1) ORDER BY merchant_id",
        )
        .bind(
            members
                .iter()
                .map(|member| member.parse::<i64>().unwrap())
                .collect::<Vec<_>>(),
        )
        .fetch_all(service.database.pool())
        .await
        .unwrap();
        assert_eq!(rows, [(admitted[0].number(),)]);
    }
}

#[tokio::test]
async fn the_same_admission_sent_again_answers_what_is_stored_and_another_one_is_refused() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let other = member_with_an_account(&service);
    let (status, first) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let asked = service
        .jaypay
        .with(|ledger| (ledger.account_lookups.len(), ledger.account_checks.len()));

    let hyphenated = {
        let number = business_number(member.parse().unwrap());
        format!("{}-{}-{}", &number[..3], &number[3..5], &number[5..])
    };
    for body in [
        admission_of(&member),
        json!({"businessNumber": hyphenated, "representativeName": format!("  {REPRESENTATIVE} "), "termsAccepted": true}),
    ] {
        let (status, again) = service.admit(&member, body).await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(again, first);
    }
    let (status, again) = admit_as_staff(&service, &member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, first);
    assert_eq!(stored(&service).await, (1, 1, 2));
    assert_eq!(
        service
            .jaypay
            .with(|ledger| (ledger.account_lookups.len(), ledger.account_checks.len())),
        asked
    );

    for body in [
        json!({"businessNumber": business_number(1), "representativeName": REPRESENTATIVE, "termsAccepted": true}),
        json!({"businessNumber": business_number(member.parse().unwrap()), "representativeName": "Lee Representative", "termsAccepted": true}),
    ] {
        let (status, answer) = service.admit(&member, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(error(&answer), "MERCHANT_ALREADY_ADMITTED");
    }

    let (status, answer) = service.admit(&other, admission_of(&member)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(error(&answer), "BUSINESS_NUMBER_TAKEN");
    assert_eq!(stored(&service).await, (1, 1, 2));
}

#[tokio::test]
async fn an_admission_names_a_checked_business_number_a_representative_and_the_terms() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let valid = business_number(member.parse().unwrap());
    let wrong_check = format!(
        "{}{}",
        &valid[..9],
        (valid[9..].parse::<u32>().unwrap() + 1) % 10
    );
    let personal = service.jaypay.member_with_balance(0);
    service
        .jaypay
        .registers_account(&personal, "Shinhan", "110-2");
    let closed = member_with_an_account(&service);
    service
        .jaypay
        .with(|ledger| ledger.invalid.insert(closed.clone()));

    for (member, body, code) in [
        (
            &member,
            json!({"businessNumber": wrong_check, "representativeName": REPRESENTATIVE, "termsAccepted": true}),
            "INVALID_BUSINESS_NUMBER",
        ),
        (
            &member,
            json!({"businessNumber": &valid[..9], "representativeName": REPRESENTATIVE, "termsAccepted": true}),
            "INVALID_BUSINESS_NUMBER",
        ),
        (
            &member,
            json!({"businessNumber": 1234567891_i64, "representativeName": REPRESENTATIVE, "termsAccepted": true}),
            "INVALID_BUSINESS_NUMBER",
        ),
        (
            &member,
            json!({"representativeName": REPRESENTATIVE, "termsAccepted": true}),
            "INVALID_BUSINESS_NUMBER",
        ),
        (
            &member,
            json!({"businessNumber": valid, "representativeName": "  ", "termsAccepted": true}),
            "INVALID_REPRESENTATIVE_NAME",
        ),
        (
            &member,
            json!({"businessNumber": valid, "representativeName": "k".repeat(101), "termsAccepted": true}),
            "INVALID_REPRESENTATIVE_NAME",
        ),
        (
            &member,
            json!({"businessNumber": valid, "representativeName": REPRESENTATIVE, "termsAccepted": false}),
            "TERMS_NOT_ACCEPTED",
        ),
        (
            &member,
            json!({"businessNumber": valid, "representativeName": REPRESENTATIVE}),
            "TERMS_NOT_ACCEPTED",
        ),
        (
            &member,
            json!({"businessNumber": valid, "representativeName": REPRESENTATIVE, "termsAccepted": "true"}),
            "TERMS_NOT_ACCEPTED",
        ),
        (&personal, admission_of(&personal), "INVALID_MERCHANT"),
        (&closed, admission_of(&closed), "INVALID_MERCHANT"),
    ] {
        let (status, answer) = service.admit(member, body.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {answer}");
        assert_eq!(error(&answer), code, "{body}");
    }

    let (status, answer) = service
        .send(
            service
                .client()
                .put(format!("{}/merchants/{member}/admission", service.service))
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &personal)
                .json(&admission_of(&member)),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(error(&answer), "NOT_YOUR_MEMBERSHIP");
    assert_eq!(stored(&service).await, (0, 0, 0));
}

#[tokio::test]
async fn the_representative_is_shown_to_the_merchant_and_the_staff_only_and_never_logged() {
    let service = Payment::start().await;
    let member = member_with_an_account(&service);
    let representative = "Representative Seen By Few";
    let body = json!({
        "businessNumber": business_number(member.parse().unwrap()),
        "representativeName": representative,
        "termsAccepted": true
    });

    let ((refused, admitted), output) = logged(async {
        let refused = service
            .admit(&member, json!({"businessNumber": "1", "representativeName": representative, "termsAccepted": true}))
            .await;
        (refused, admit_as_staff(&service, &member, body).await)
    })
    .await;

    assert_eq!(refused.0, StatusCode::BAD_REQUEST);
    assert_eq!(admitted.0, StatusCode::OK, "{}", admitted.1);
    assert_eq!(admitted.1["representativeName"], representative);
    let by: String = sqlx::query_scalar("SELECT admitted_by FROM merchant_admission")
        .fetch_one(service.database.pool())
        .await
        .unwrap();
    assert_eq!(by, STAFF);
    let lines = output.lines();
    assert!(
        lines
            .iter()
            .any(|line| line.contains("was admitted as a merchant")),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.contains(representative)),
        "{lines:?}"
    );

    let path = format!("{}/merchants/{member}", service.service);
    let (_, key) = issue_key(&service, &member).await;
    let readers = [
        (
            service
                .client()
                .get(&path)
                .header("x-jaypay-customer-site", "1")
                .header("x-jaypay-member-id", &member),
            true,
        ),
        (
            service.client().get(&path).header("x-jaypay-staff", STAFF),
            true,
        ),
        (
            service.client().get(&path).header(
                "authorization",
                format!("Bearer {}", key["key"].as_str().unwrap()),
            ),
            false,
        ),
        (service.client().get(&path), false),
    ];
    for (request, sees_the_representative) in readers {
        let (status, read) = service.send(request).await;
        assert_eq!(status, StatusCode::OK, "{read}");
        assert_eq!(
            read["businessNumber"],
            business_number(member.parse().unwrap())
        );
        assert_eq!(read["admittedAt"], admitted.1["admittedAt"]);
        assert_eq!(
            read.get("representativeName").is_some(),
            sees_the_representative,
            "{read}"
        );
    }
}

#[tokio::test]
async fn a_merchant_0_22_0_wrote_on_this_schema_takes_no_payment_until_it_is_admitted_on_its_terms()
{
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let member = member_with_an_account(&service);
    sqlx::query(ENROLL_OF_0_22_0)
        .bind(member.parse::<i64>().unwrap())
        .bind(180)
        .execute(service.database.pool())
        .await
        .unwrap();
    assert_eq!(stored(&service).await, (1, 0, 2));

    let (status, answer) = service
        .post(&payment(&request_id(), &payer, &member, "1000"))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "INVALID_MERCHANT");
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
    let (read, _) = service.get(&format!("/merchants/{member}")).await;
    assert_eq!(read, StatusCode::NOT_FOUND);

    let (status, admitted) = service.admit(&member, admission_of(&member)).await;
    assert_eq!(status, StatusCode::OK, "{admitted}");
    assert_eq!(admitted["feeRateBasisPoints"], 180);
    assert_eq!(stored(&service).await, (1, 1, 2));

    let paid = service
        .pay(&payment(&request_id(), &payer, &member, "1000"))
        .await;
    assert_eq!(paid["feeRateBasisPoints"], 180);
    assert_eq!(paid["fee"], 18);
}

#[tokio::test]
async fn a_payout_goes_to_the_account_registered_after_the_admission_and_no_hold_is_set() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("Shinhan", "110-old").await;
    let payment_id = service.paid(&merchant, 9700).await;
    service
        .jaypay
        .registers_account(&merchant, "Shinhan", "110-new");

    service.settle().await;

    assert_eq!(service.jaypay.landed_on("110-new").len(), 1);
    assert_eq!(service.jaypay.landed(), 1);
    assert_eq!(service.status_of(payment_id).await, "SETTLED");
    assert_eq!(
        service
            .count("SELECT count(*) FROM payment WHERE settlement_hold IS NOT NULL")
            .await,
        0
    );
}

#[tokio::test]
async fn a_merchant_that_is_no_corporate_member_any_more_takes_no_payment() {
    let service = Payment::start().await;
    let payer = service.jaypay.member_with_balance(10_000);
    let merchant = service.merchant().await;
    service
        .jaypay
        .with(|ledger| ledger.corporate.remove(&merchant));

    let (status, answer) = service
        .post(&payment(&request_id(), &payer, &merchant, "1000"))
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(error(&answer), "INVALID_MERCHANT");
    assert_eq!(service.count("SELECT count(*) FROM payment").await, 0);
}
