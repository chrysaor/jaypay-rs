mod support;

use std::time::Duration;

use axum::http::HeaderValue;
use banking_service::{
    NAME,
    adapter::bank::{HELD_BY, UNANSWERED_CHECK_ACCOUNT_SUFFIX},
    domain::payout_account::{Destination, eligible_at},
    payout_account_routes,
};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{Guard, TOKEN_HEADER, guard},
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use support::{
    Banking, COMPANY_BANK_ACCOUNT_NUMBER, Reply,
    backup::{Backup, Bank},
    business_zone,
    identity::{GATEWAY_SUBJECT, PAYMENT, REMITTANCE, proven, subject},
    payout_sender::{answered, wait_for_claims},
    serve,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::time::timeout;

const HOLDER: &str = "0000000017";
const PATIENCE: Duration = Duration::from_secs(10);

struct Accounts {
    banking: Banking,
    proven: [std::net::SocketAddr; 2],
    declared: std::net::SocketAddr,
    gateway: HeaderValue,
    payment: HeaderValue,
    remittance: HeaderValue,
}

impl Accounts {
    async fn start() -> Self {
        let accounts = Self::start_while_the_old_sender_is_open().await;
        accounts.banking.closes_the_old_payout_sender().await;
        accounts
    }

    async fn start_while_the_old_sender_is_open() -> Self {
        let banking = Banking::start().await;
        let (verifier, [gateway, payment, remittance]) = proven(
            NAME,
            [GATEWAY_SUBJECT, &subject(PAYMENT), &subject(REMITTANCE)],
        )
        .await;
        let mut instances = Vec::new();
        for _ in 0..2 {
            let routes = payout_account_routes(
                banking.postgres.database().await,
                business_zone(),
                banking.bank.clone(),
            );
            let guarded = Guard::proven(NAME, &Metrics::default(), verifier.clone());
            instances.push(serve(guard(routes, guarded)).await);
        }
        let routes = payout_account_routes(
            banking.database.clone(),
            business_zone(),
            banking.bank.clone(),
        );
        let declared = serve(guard(routes, Guard::declared(NAME, &Metrics::default()))).await;
        Self {
            banking,
            proven: instances.try_into().unwrap(),
            declared,
            gateway,
            payment,
            remittance,
        }
    }

    fn asked(
        &self,
        method: Method,
        address: std::net::SocketAddr,
        path: &str,
    ) -> reqwest::RequestBuilder {
        reqwest::Client::new().request(
            method,
            format!("http://{address}/banking/payout-accounts/{path}"),
        )
    }

    fn by_the_merchant(
        &self,
        instance: usize,
        method: Method,
        merchant: &str,
    ) -> reqwest::RequestBuilder {
        self.asked(method, self.proven[instance], merchant)
            .header(TOKEN_HEADER, self.gateway.clone())
            .header("x-jaypay-customer-site", "true")
            .header("x-jaypay-member-id", merchant)
    }

    async fn first_at(&self, instance: usize, merchant: &str, body: &Value) -> (StatusCode, Value) {
        answered(
            self.asked(
                Method::POST,
                self.proven[instance],
                &format!("{merchant}/designation"),
            )
            .header(TOKEN_HEADER, self.payment.clone())
            .json(body),
        )
        .await
    }

    async fn first(&self, merchant: &str, number: &str) -> Value {
        let (status, designated) = self.first_at(0, merchant, &first(number)).await;
        assert_eq!(status, StatusCode::OK, "{designated}");
        designated
    }

    async fn replace(&self, merchant: &str, number: &str, seen: i64) -> (StatusCode, Value) {
        self.replace_at(0, merchant, number, seen).await
    }

    async fn replace_at(
        &self,
        instance: usize,
        merchant: &str,
        number: &str,
        seen: i64,
    ) -> (StatusCode, Value) {
        answered(
            self.by_the_merchant(instance, Method::PUT, merchant)
                .json(&replacement(number, seen)),
        )
        .await
    }

    async fn read(&self, merchant: &str) -> (StatusCode, Value) {
        answered(self.by_the_merchant(1, Method::GET, merchant)).await
    }

    async fn rows(&self) -> Vec<(i64, i64, i64, String, String)> {
        sqlx::query_as(
            "SELECT merchant_id, revision, account_id, source, actor FROM payout_designation \
             ORDER BY merchant_id, revision",
        )
        .fetch_all(self.banking.database.pool())
        .await
        .unwrap()
    }
}

fn first(number: &str) -> Value {
    json!({
        "bankCode": "004", "bankAccountNumber": number,
        "holderBusinessNumber": HOLDER, "source": "ADMISSION",
    })
}

fn first_from(source: &str, number: &str) -> Value {
    let mut body = first(number);
    body["source"] = json!(source);
    body
}

fn replacement(number: &str, seen: i64) -> Value {
    json!({ "bankCode": "004", "bankAccountNumber": number, "expectedRevision": seen })
}

fn instant(value: &Value) -> OffsetDateTime {
    OffsetDateTime::parse(value.as_str().unwrap(), &Rfc3339).unwrap()
}

#[tokio::test]
async fn an_account_that_comes_back_keeps_its_id_and_each_change_is_a_revision_with_its_own_wait() {
    let accounts = Accounts::start().await;
    let designated = accounts.first("7", "110-1234567").await;
    assert_eq!(
        designated,
        json!({
            "merchantId": "7", "accountId": "1", "revision": 1,
            "bankCode": "004", "bankName": "KB Kookmin Bank",
            "bankAccountNumber": "****4567", "source": "ADMISSION",
            "designatedAt": designated["designatedAt"], "eligibleAt": designated["eligibleAt"],
        })
    );
    assert_eq!(
        Ok(instant(&designated["eligibleAt"])),
        eligible_at(&business_zone(), instant(&designated["designatedAt"]))
    );

    let (status, away) = accounts.replace("7", "110-7654321", 1).await;
    assert_eq!(status, StatusCode::OK, "{away}");
    let (status, back) = accounts.replace("7", "110 123 4567", 2).await;
    assert_eq!(status, StatusCode::OK, "{back}");
    assert_eq!(
        (&away["revision"], &back["revision"]),
        (&json!(2), &json!(3))
    );
    assert!(instant(&back["designatedAt"]) > instant(&away["designatedAt"]));

    let (status, repeated) = accounts.replace("7", "1101234567", 1).await;
    assert_eq!((status, &repeated), (StatusCode::OK, &back));
    assert_eq!(accounts.read("7").await, (StatusCode::OK, back));
    let rows = accounts.rows().await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].2, rows[2].2);
    assert_ne!(rows[0].2, rows[1].2);
    assert_eq!(
        rows.iter()
            .map(|row| (row.3.as_str(), row.4.as_str()))
            .collect::<Vec<_>>(),
        [
            ("ADMISSION", "payment-service"),
            ("MERCHANT", "7"),
            ("MERCHANT", "7")
        ]
    );
}

#[tokio::test]
async fn the_payout_account_and_the_funding_account_do_not_move_each_other_and_share_no_id() {
    let accounts = Accounts::start().await;
    let banking = &accounts.banking;
    banking.members.answer("7", Reply::member(true));
    let (_, funding) = banking.replace("7", "200-1").await;

    accounts.first("7", "300-1").await;
    accounts.replace("7", "300-2", 1).await;

    let (_, still) = banking.get("/banking/account/7").await;
    assert_eq!(still, funding);
    let read_by_0_22_0: String = sqlx::query_scalar(
        "SELECT bank_account_number FROM registered_bank_account \
         WHERE membership_id = '7' ORDER BY registered_bank_account_id DESC LIMIT 1",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(read_by_0_22_0, "200-1");
    let (_, before) = accounts.read("7").await;

    for number in ["200-2", "200-3", "200-1"] {
        let (status, answer) = banking.replace("7", number).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    assert_eq!(accounts.read("7").await.1, before);
    let shared: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM merchant_bank_account \
         JOIN registered_bank_account ON registered_bank_account_id = account_id",
    )
    .fetch_one(banking.database.pool())
    .await
    .unwrap();
    assert_eq!(shared, 0);
}

#[tokio::test]
async fn a_change_that_saw_an_older_revision_is_refused_with_the_masked_account_of_now() {
    let accounts = Accounts::start().await;
    accounts.first("7", "110-1111111").await;
    let (_, now) = accounts.replace("7", "110-2222222", 1).await;

    let (status, refused) = accounts.replace("7", "110-3333333", 1).await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_ACCOUNT_CHANGED");
    assert_eq!(refused["payoutAccount"], now);
    assert!(!refused.to_string().contains("2222222"), "{refused}");
    assert_eq!(accounts.rows().await.len(), 2);
}

#[tokio::test]
async fn a_merchant_without_a_designation_is_told_so_and_its_funding_account_is_not_taken() {
    let accounts = Accounts::start().await;
    accounts.banking.members.answer("7", Reply::member(true));
    accounts.banking.replace("7", "200-1").await;

    let (read, missing) = accounts.read("7").await;
    let (changed, refused) = accounts.replace("7", "110-1", 1).await;

    assert_eq!(read, StatusCode::NOT_FOUND);
    assert_eq!(changed, StatusCode::CONFLICT);
    for answer in [missing, refused] {
        assert_eq!(answer["error"], "PAYOUT_ACCOUNT_NOT_DESIGNATED");
    }
    assert_eq!(accounts.rows().await, []);
}

#[tokio::test]
async fn an_account_the_bank_does_not_confirm_for_the_holder_of_before_leaves_the_designation() {
    let accounts = Accounts::start().await;
    let before = accounts.first("7", &format!("1{HELD_BY}{HOLDER}")).await;

    for (number, status, code) in [
        (
            format!("2{HELD_BY}0000000024"),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_HOLDER_MISMATCH",
        ),
        (
            "2-refused-account-suspended".to_owned(),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_SUSPENDED",
        ),
        (
            format!("2{UNANSWERED_CHECK_ACCOUNT_SUFFIX}"),
            StatusCode::SERVICE_UNAVAILABLE,
            "BANK_ACCOUNT_NOT_CONFIRMED",
        ),
        (
            COMPANY_BANK_ACCOUNT_NUMBER.replace('-', " "),
            StatusCode::BAD_REQUEST,
            "INVALID_BANK_ACCOUNT",
        ),
    ] {
        let (answer, refused) = accounts.replace("7", &number, 1).await;
        assert_eq!(answer, status, "{number} {refused}");
        assert_eq!(refused["error"], code, "{number}");
        let (first_answer, refused) = accounts.first_at(0, "8", &first(&number)).await;
        assert_eq!(first_answer, status, "{number} {refused}");
    }

    assert_eq!(accounts.read("7").await.1, before);
    assert_eq!(accounts.rows().await.len(), 1);
}

#[tokio::test]
async fn only_the_signed_in_merchant_behind_a_proven_gateway_changes_its_account() {
    let accounts = Accounts::start().await;
    let before = accounts.first("7", "110-1").await;
    let [address, _] = accounts.proven;
    let put = |address| {
        accounts
            .asked(Method::PUT, address, "7")
            .json(&replacement("110-2", 1))
    };
    let gateway = || put(address).header(TOKEN_HEADER, accounts.gateway.clone());
    let site = |request: reqwest::RequestBuilder| request.header("x-jaypay-customer-site", "true");

    for (who, request) in [
        ("nobody", put(address)),
        ("no site", gateway()),
        ("staff", gateway().header("x-jaypay-staff", "operator-kim")),
        (
            "staff and a site",
            site(gateway())
                .header("x-jaypay-member-id", "7")
                .header("x-jaypay-staff", "operator-kim"),
        ),
        ("a site without a member", site(gateway())),
        (
            "another member",
            site(gateway()).header("x-jaypay-member-id", "8"),
        ),
        (
            "two members",
            site(gateway())
                .header("x-jaypay-member-id", "7")
                .header("x-jaypay-member-id", "7"),
        ),
        (
            "payment-service",
            put(address).header(TOKEN_HEADER, accounts.payment.clone()),
        ),
        (
            "a name that is only declared",
            site(put(accounts.declared)).header("x-jaypay-member-id", "7"),
        ),
    ] {
        let (status, refused) = answered(request).await;
        assert!(
            [StatusCode::FORBIDDEN, StatusCode::UNAUTHORIZED].contains(&status),
            "{who} {status} {refused}"
        );
    }
    assert_eq!(accounts.read("7").await.1, before);
    assert_eq!(accounts.rows().await.len(), 1);
}

#[tokio::test]
async fn only_payment_service_designates_and_only_it_the_staff_and_the_merchant_read() {
    let accounts = Accounts::start().await;
    let [address, _] = accounts.proven;
    let post = |address| {
        accounts
            .asked(Method::POST, address, "7/designation")
            .json(&first("110-1"))
    };
    for (who, request) in [
        ("nobody", post(address)),
        (
            "the gateway",
            post(address).header(TOKEN_HEADER, accounts.gateway.clone()),
        ),
        (
            "remittance-service",
            post(address).header(TOKEN_HEADER, accounts.remittance.clone()),
        ),
        (
            "a name that is only declared",
            post(accounts.declared).header("x-jaypay-service", PAYMENT),
        ),
    ] {
        let (status, refused) = answered(request).await;
        assert!(
            [StatusCode::FORBIDDEN, StatusCode::UNAUTHORIZED].contains(&status),
            "{who} {status} {refused}"
        );
    }
    assert_eq!(accounts.rows().await, []);

    accounts.first("7", "110-1").await;
    let get = || accounts.asked(Method::GET, address, "7");
    for (who, request, expected) in [
        (
            "payment-service",
            get().header(TOKEN_HEADER, accounts.payment.clone()),
            StatusCode::OK,
        ),
        (
            "staff",
            get()
                .header(TOKEN_HEADER, accounts.gateway.clone())
                .header("x-jaypay-staff", "operator-kim"),
            StatusCode::OK,
        ),
        (
            "another member",
            get()
                .header(TOKEN_HEADER, accounts.gateway.clone())
                .header("x-jaypay-customer-site", "true")
                .header("x-jaypay-member-id", "8"),
            StatusCode::FORBIDDEN,
        ),
        (
            "nobody behind the gateway",
            get().header(TOKEN_HEADER, accounts.gateway.clone()),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let (status, answer) = answered(request).await;
        assert_eq!(status, expected, "{who} {answer}");
    }
}

#[tokio::test]
async fn a_later_delivery_of_a_first_designation_answers_the_one_that_is_there() {
    let accounts = Accounts::start().await;
    let designated = accounts.first("7", "110-1").await;
    let mut seed = first("110-2");
    seed["source"] = json!("SEED");

    for body in [first("110-1"), seed] {
        let (status, answer) = accounts.first_at(1, "7", &body).await;
        assert_eq!((status, &answer), (StatusCode::OK, &designated));
    }

    assert_eq!(accounts.rows().await.len(), 1);
}

#[tokio::test]
async fn a_request_that_names_no_usable_account_is_refused_before_the_bank_is_asked() {
    let accounts = Accounts::start().await;
    accounts.first("7", "110-1").await;
    let changed = |field: &str, value: Value, mut body: Value| {
        body[field] = value;
        body
    };
    for (body, code) in [
        (
            changed("bankCode", json!("999"), replacement("110-2", 1)),
            "INVALID_PAYOUT_ACCOUNT",
        ),
        (
            changed("bankAccountNumber", json!(" - "), replacement("110-2", 1)),
            "INVALID_PAYOUT_ACCOUNT",
        ),
        (
            changed("expectedRevision", Value::Null, replacement("110-2", 1)),
            "INVALID_EXPECTED_REVISION",
        ),
    ] {
        let (status, refused) =
            answered(accounts.by_the_merchant(0, Method::PUT, "7").json(&body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {refused}");
        assert_eq!(refused["error"], code, "{body}");
    }
    for (body, code) in [
        (
            changed("holderBusinessNumber", json!("1"), first("110-1")),
            "INVALID_BUSINESS_NUMBER",
        ),
        (
            changed("source", json!("STAFF"), first("110-1")),
            "INVALID_DESIGNATION_SOURCE",
        ),
    ] {
        let (status, refused) = accounts.first_at(0, "8", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {refused}");
        assert_eq!(refused["error"], code, "{body}");
    }
    let (status, _) = accounts.first_at(0, "07", &first("110-1")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn two_instances_at_once_make_one_first_designation_and_let_one_change_through() {
    let accounts = Accounts::start().await;
    let mut barrier = accounts.banking.database.begin().await.unwrap();
    hold(&mut barrier).await;
    let (one, other) = (first("110-1"), first("110-2"));
    let firsts = async {
        tokio::join!(
            accounts.first_at(0, "7", &one),
            accounts.first_at(1, "7", &other)
        )
    };
    tokio::pin!(firsts);
    tokio::select! {
        answers = &mut firsts => panic!("a designation did not wait {answers:?}"),
        waited = timeout(PATIENCE, wait_for_claims(&mut barrier, 2)) => waited.unwrap(),
    }
    barrier.commit().await.unwrap();
    let (one, other) = timeout(PATIENCE, firsts).await.unwrap();
    assert_eq!(one, other);
    assert_eq!(one.0, StatusCode::OK, "{}", one.1);

    let mut barrier = accounts.banking.database.begin().await.unwrap();
    hold(&mut barrier).await;
    let changes = async {
        tokio::join!(
            accounts.replace_at(0, "7", "110-3", 1),
            accounts.replace_at(1, "7", "110-4", 1)
        )
    };
    tokio::pin!(changes);
    tokio::select! {
        answers = &mut changes => panic!("a change did not wait {answers:?}"),
        waited = timeout(PATIENCE, wait_for_claims(&mut barrier, 2)) => waited.unwrap(),
    }
    barrier.commit().await.unwrap();
    let (one, other) = timeout(PATIENCE, changes).await.unwrap();

    let (won, lost) = if one.0 == StatusCode::OK {
        (one, other)
    } else {
        (other, one)
    };
    assert_eq!((won.0, lost.0), (StatusCode::OK, StatusCode::CONFLICT));
    assert_eq!(lost.1["payoutAccount"], won.1);
    assert_eq!(accounts.rows().await.len(), 2);
}

#[tokio::test]
async fn no_payout_account_is_designated_or_changed_while_the_old_sender_is_open() {
    let accounts = Accounts::start_while_the_old_sender_is_open().await;
    let pool = accounts.banking.database.pool();
    sqlx::query(
        "WITH account AS (INSERT INTO merchant_bank_account (merchant_id, bank_code, account_number) \
         VALUES (9, '004', $2) RETURNING merchant_id, account_id) \
         INSERT INTO payout_designation (merchant_id, revision, account_id, holder_business_number, \
         source, actor, designated_at, eligible_at) \
         SELECT merchant_id, 1, account_id, $1, 'SEED', 'payment-service', now(), \
         now() + interval '2 days' FROM account",
    )
    .bind(HOLDER)
    .bind(Destination::named("004", "110-9").unwrap().account_number())
    .execute(pool)
    .await
    .unwrap();
    let before = accounts.rows().await;
    let held_by_another = format!("2{HELD_BY}0000000024");
    let firsts = [
        ("7", first_from("ADMISSION", "110-1")),
        ("8", first_from("SEED", "110-2")),
        ("10", first_from("MERCHANT", "110-3")),
    ];

    for (merchant, body) in firsts
        .iter()
        .chain(&[("11", first_from("ADMISSION", &held_by_another))])
    {
        let (status, refused) = accounts.first_at(0, merchant, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body} {refused}");
        assert_eq!(refused["error"], "OLD_PAYOUT_SENDER_NOT_CLOSED", "{body}");
    }
    for number in ["110-9-1", held_by_another.as_str()] {
        let (status, refused) = accounts.replace("9", number, 1).await;
        assert_eq!(status, StatusCode::CONFLICT, "{number} {refused}");
        assert_eq!(refused["error"], "OLD_PAYOUT_SENDER_NOT_CLOSED", "{number}");
    }
    let (status, kept) = accounts.replace("9", "110-9", 1).await;
    assert_eq!((status, &kept["revision"]), (StatusCode::OK, &json!(1)));
    let (status, read) = accounts.read("9").await;
    assert_eq!((status, &read), (StatusCode::OK, &kept));
    let (status, seed) = accounts
        .first_at(1, "9", &first_from("SEED", "110-4"))
        .await;
    assert_eq!((status, &seed), (StatusCode::OK, &kept));
    assert_eq!(accounts.rows().await, before);
    let accounts_kept: i64 = sqlx::query_scalar("SELECT count(*) FROM merchant_bank_account")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(accounts_kept, 1);

    accounts.banking.closes_the_old_payout_sender().await;

    for (merchant, body) in &firsts {
        let (status, designated) = accounts.first_at(1, merchant, body).await;
        assert_eq!(status, StatusCode::OK, "{body} {designated}");
        assert_eq!(designated["revision"], 1, "{body}");
    }
    let (status, changed) = accounts.replace("9", "110-9-1", 1).await;
    assert_eq!(
        (status, &changed["revision"]),
        (StatusCode::OK, &json!(2)),
        "{changed}"
    );
    let designated: Vec<(i64, i64)> = accounts
        .rows()
        .await
        .iter()
        .map(|row| (row.0, row.1))
        .collect();
    assert_eq!(designated, [(7, 1), (8, 1), (9, 1), (9, 2), (10, 1)]);
}

#[tokio::test]
async fn the_closure_is_read_again_where_the_designation_is_written() {
    let accounts = Accounts::start().await;
    accounts.first("7", "110-1").await;
    let mut barrier = accounts.banking.database.begin().await.unwrap();
    hold(&mut barrier).await;
    let asked = accounts.replace_at(0, "7", "110-3", 1);
    tokio::pin!(asked);
    tokio::select! {
        answer = &mut asked => panic!("a change did not wait {answer:?}"),
        waited = timeout(PATIENCE, wait_for_claims(&mut barrier, 1)) => waited.unwrap(),
    }
    sqlx::query("DELETE FROM old_payout_sender_closure")
        .execute(accounts.banking.database.pool())
        .await
        .unwrap();
    barrier.commit().await.unwrap();
    let change = timeout(PATIENCE, asked).await.unwrap();

    assert_eq!(change.0, StatusCode::CONFLICT, "{}", change.1);
    assert_eq!(change.1["error"], "OLD_PAYOUT_SENDER_NOT_CLOSED");
    assert_eq!(accounts.rows().await.len(), 1);
}

#[tokio::test]
async fn a_first_account_the_merchant_names_is_kept_with_the_merchant_as_its_actor() {
    let accounts = Accounts::start().await;

    for (merchant, source) in [("7", "MERCHANT"), ("8", "SEED"), ("9", "ADMISSION")] {
        let (status, designated) = accounts
            .first_at(0, merchant, &first_from(source, "110-1"))
            .await;
        assert_eq!(status, StatusCode::OK, "{source} {designated}");
        assert_eq!(designated["source"], source);
    }

    assert_eq!(
        accounts
            .rows()
            .await
            .iter()
            .map(|row| (row.0, row.3.as_str(), row.4.as_str()))
            .collect::<Vec<_>>(),
        [
            (7, "MERCHANT", "7"),
            (8, "SEED", "payment-service"),
            (9, "ADMISSION", "payment-service")
        ]
    );
}

#[tokio::test]
async fn a_merchant_that_names_another_first_account_than_the_one_kept_is_told_it_changed() {
    let accounts = Accounts::start().await;
    let kept = accounts.first("7", "110-1111111").await;

    let (status, refused) = accounts
        .first_at(1, "7", &first_from("MERCHANT", "110-2222222"))
        .await;

    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_ACCOUNT_CHANGED");
    assert_eq!(refused["payoutAccount"], kept);
    assert!(!refused.to_string().contains("1111111"), "{refused}");
    let (status, same) = accounts
        .first_at(1, "7", &first_from("MERCHANT", "110 111 1111"))
        .await;
    assert_eq!((status, &same), (StatusCode::OK, &kept));
    assert_eq!(accounts.rows().await.len(), 1);
}

#[tokio::test]
async fn two_first_accounts_a_merchant_names_at_once_keep_one_and_tell_the_other_it_changed() {
    let accounts = Accounts::start().await;
    let mut barrier = accounts.banking.database.begin().await.unwrap();
    hold(&mut barrier).await;
    let (one, other) = (
        first_from("MERCHANT", "110-1"),
        first_from("MERCHANT", "110-2"),
    );
    let firsts = async {
        tokio::join!(
            accounts.first_at(0, "7", &one),
            accounts.first_at(1, "7", &other)
        )
    };
    tokio::pin!(firsts);
    tokio::select! {
        answers = &mut firsts => panic!("a designation did not wait {answers:?}"),
        waited = timeout(PATIENCE, wait_for_claims(&mut barrier, 2)) => waited.unwrap(),
    }
    barrier.commit().await.unwrap();
    let (one, other) = timeout(PATIENCE, firsts).await.unwrap();

    let (won, lost) = if one.0 == StatusCode::OK {
        (one, other)
    } else {
        (other, one)
    };
    assert_eq!(
        (won.0, lost.0),
        (StatusCode::OK, StatusCode::CONFLICT),
        "{} {}",
        won.1,
        lost.1
    );
    assert_eq!(lost.1["error"], "PAYOUT_ACCOUNT_CHANGED");
    assert_eq!(lost.1["payoutAccount"], won.1);
    assert_eq!(accounts.rows().await.len(), 1);
}

async fn hold(db: &mut sqlx::PgConnection) {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('7', 292))")
        .execute(db)
        .await
        .unwrap();
}

async fn registered(accounts: &Accounts, member: &str, bank: &str, number: &str) -> String {
    let banking = &accounts.banking;
    banking.members.answer(member, Reply::member(true));
    let seen = banking.seen_change(member).await;
    let mut body: Value =
        serde_json::from_str(&support::replacement(member, number, &seen)).unwrap();
    body["bankName"] = json!(bank);
    let (status, answer) = banking
        .post_json("/banking/account/register", &body.to_string())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["registeredBankAccountId"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn of_registration(registration: &str) -> Value {
    json!({
        "accountRegistration": registration, "holderBusinessNumber": HOLDER, "source": "ADMISSION",
    })
}

#[tokio::test]
async fn a_first_designation_takes_the_registration_that_was_checked_and_not_the_current_account() {
    let accounts = Accounts::start().await;
    let checked = registered(&accounts, "7", "KB bank", "110-1111111").await;
    registered(&accounts, "7", "Shinhan Bank", "220-2222222").await;

    let (status, designated) = accounts.first_at(0, "7", &of_registration(&checked)).await;

    assert_eq!(status, StatusCode::OK, "{designated}");
    assert_eq!(designated["bankCode"], "004");
    assert_eq!(designated["bankAccountNumber"], "****1111");
    assert_eq!(designated["source"], "ADMISSION");
}

#[tokio::test]
async fn a_registration_that_gives_no_sure_account_designates_nothing_and_says_why() {
    let accounts = Accounts::start().await;
    let of_another = registered(&accounts, "8", "KB bank", "110-1").await;
    let unlisted = registered(&accounts, "7", "The bank on the corner", "110-2").await;
    let held_by_another =
        registered(&accounts, "7", "KB bank", &format!("3{HELD_BY}0000000024")).await;

    for (registration, status, code) in [
        (
            of_another.as_str(),
            StatusCode::NOT_FOUND,
            "REGISTERED_ACCOUNT_NOT_FOUND",
        ),
        (
            "999999",
            StatusCode::NOT_FOUND,
            "REGISTERED_ACCOUNT_NOT_FOUND",
        ),
        (
            unlisted.as_str(),
            StatusCode::CONFLICT,
            "BANK_NAME_NOT_LISTED",
        ),
        (
            held_by_another.as_str(),
            StatusCode::BAD_REQUEST,
            "BANK_ACCOUNT_HOLDER_MISMATCH",
        ),
    ] {
        let (answered, refused) = accounts
            .first_at(0, "7", &of_registration(registration))
            .await;
        assert_eq!(answered, status, "{registration} {refused}");
        assert_eq!(refused["error"], code, "{registration}");
    }
    assert_eq!(accounts.rows().await, []);
}

#[tokio::test]
async fn a_first_designation_names_its_account_in_one_way() {
    let accounts = Accounts::start().await;
    let registration = registered(&accounts, "7", "KB bank", "110-1").await;
    let mut both = first("110-1");
    both["accountRegistration"] = json!(registration);
    let neither = json!({ "holderBusinessNumber": HOLDER, "source": "ADMISSION" });

    for body in [both, neither, of_registration("0"), of_registration("x")] {
        let (status, refused) = accounts.first_at(0, "7", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body} {refused}");
        assert_eq!(refused["error"], "INVALID_PAYOUT_ACCOUNT", "{body}");
    }
    assert_eq!(accounts.rows().await, []);
}

impl Accounts {
    async fn preview(&self, merchant: &str, holder: &str) -> (StatusCode, Value) {
        answered(
            self.asked(
                Method::POST,
                self.proven[0],
                &format!("{merchant}/designation/preview"),
            )
            .header(TOKEN_HEADER, self.payment.clone())
            .json(&json!({ "holderBusinessNumber": holder })),
        )
        .await
    }
}

#[tokio::test]
async fn a_preview_says_what_a_designation_from_the_current_account_would_do_and_keeps_nothing() {
    let accounts = Accounts::start().await;
    registered(&accounts, "1", "KB bank", "110-1").await;
    let ready = registered(&accounts, "1", "KB bank", "110-2").await;
    registered(&accounts, "3", "The bank on the corner", "110-3").await;
    registered(&accounts, "4", "KB bank", &format!("4{HELD_BY}0000000024")).await;
    registered(&accounts, "5", "KB bank", "110-5-suspended-later").await;
    registered(&accounts, "6", "KB bank", &format!("6{HELD_BY}{HOLDER}")).await;
    accounts.first("7", "110-7").await;
    let kept = accounts.rows().await;

    for (merchant, outcome) in [
        ("1", "READY"),
        ("2", "NO_FUNDING_ACCOUNT"),
        ("3", "BANK_NAME_NOT_LISTED"),
        ("4", "BANK_ACCOUNT_HOLDER_MISMATCH"),
        ("5", "READY"),
        ("6", "READY"),
        ("7", "DESIGNATED"),
    ] {
        let (status, answer) = accounts.preview(merchant, HOLDER).await;
        assert_eq!(status, StatusCode::OK, "{merchant} {answer}");
        assert_eq!(answer["outcome"], outcome, "{merchant} {answer}");
        assert_eq!(answer["merchantId"], merchant);
        assert!(!answer.to_string().contains("110-"), "{answer}");
        if outcome == "READY" {
            let named = answer["accountRegistration"].as_str().unwrap();
            let (status, designated) = accounts
                .first_at(1, merchant, &of_registration(named))
                .await;
            assert_eq!(status, StatusCode::OK, "{merchant} {designated}");
        } else {
            assert_eq!(answer["accountRegistration"], Value::Null, "{answer}");
        }
        if merchant == "1" {
            assert_eq!(answer["accountRegistration"], ready);
        }
    }

    let designated: Vec<i64> = accounts.rows().await.iter().map(|row| row.0).collect();
    assert_eq!(designated, [1, 5, 6, 7]);
    assert_eq!(kept.len(), 1);
}

#[tokio::test]
async fn a_preview_alone_leaves_every_table_as_it_was_and_answers_only_payment_service() {
    let accounts = Accounts::start_while_the_old_sender_is_open().await;
    registered(&accounts, "1", "KB bank", "110-1").await;

    let (status, answer) = accounts.preview("1", HOLDER).await;
    assert_eq!(
        (status, &answer["outcome"]),
        (StatusCode::OK, &json!("READY"))
    );
    let (status, refused) = accounts.preview("1", "17").await;
    assert_eq!(
        (status, &refused["error"]),
        (StatusCode::BAD_REQUEST, &json!("INVALID_BUSINESS_NUMBER"))
    );
    for identity in [&accounts.gateway, &accounts.remittance] {
        let (status, refused) = answered(
            accounts
                .asked(Method::POST, accounts.proven[0], "1/designation/preview")
                .header(TOKEN_HEADER, identity.clone())
                .json(&json!({ "holderBusinessNumber": HOLDER })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    }

    assert_eq!(accounts.rows().await, []);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM merchant_bank_account")
        .fetch_one(accounts.banking.database.pool())
        .await
        .unwrap();
    assert_eq!(kept, 0);
}

#[tokio::test]
async fn a_bank_restored_from_before_the_closure_keeps_no_payout_account_and_designates_none_until_it_is_closed_again()
 {
    let accounts = Accounts::start_while_the_old_sender_is_open().await;
    let before_the_closure = Backup::of(&accounts.banking.postgres).await;
    accounts.banking.closes_the_old_payout_sender().await;
    let designated = accounts.first("7", "110-1").await;
    assert_eq!(
        accounts.read("7").await,
        (StatusCode::OK, designated.clone())
    );

    before_the_closure
        .restore(&accounts.banking.postgres, Bank::KeepsWhatItReceived)
        .await;

    let (status, lost) = accounts.read("7").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{lost}");
    assert_eq!(lost["error"], "PAYOUT_ACCOUNT_NOT_DESIGNATED");
    for instance in 0..2 {
        let (status, refused) = accounts.first_at(instance, "7", &first("110-1")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"], "OLD_PAYOUT_SENDER_NOT_CLOSED");
    }
    let (status, refused) = accounts.replace("7", "110-2", 1).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "PAYOUT_ACCOUNT_NOT_DESIGNATED");
    assert_eq!(accounts.rows().await, []);

    accounts.banking.closes_the_old_payout_sender().await;

    let again = accounts.first("7", "110-1").await;
    assert_eq!(again["revision"], 1);
    assert_eq!(
        Ok(instant(&again["eligibleAt"])),
        eligible_at(&business_zone(), instant(&again["designatedAt"]))
    );
    assert!(instant(&again["designatedAt"]) > instant(&designated["designatedAt"]));
}
