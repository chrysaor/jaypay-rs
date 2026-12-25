mod support;
use jaypay_common::instant::parse;
use jaypay_common::instant::text;
use reqwest::StatusCode;
use serde_json::Value;
use support::{Remittance, error, id, request_id, to_member};
use time::Duration;
use time::OffsetDateTime;
use uuid::Uuid;

const SITE: &str = "x-jaypay-customer-site";
const MEMBER: &str = "x-jaypay-member-id";

struct Stored<'a> {
    from: &'a str,
    to_member: Option<&'a str>,
    status: &'a str,
    requested_at: OffsetDateTime,
}

async fn insert(remittance: &Remittance, stored: Stored<'_>) -> String {
    let id = Uuid::new_v4();
    let (kind, bank_name, account) = match stored.to_member {
        Some(_) => ("MEMBER", None, None),
        None => ("BANK_ACCOUNT", Some("Jay Bank"), Some("1002")),
    };
    sqlx::query(
        "INSERT INTO remittance (remittance_id, request_id, from_membership_id, remittance_type, to_membership_id, \
         to_bank_name, to_bank_account_number, amount, remittance_status, requested_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 1000, $8, $9, $9)",
    )
    .bind(id)
    .bind(format!("history-{id}"))
    .bind(stored.from.parse::<i64>().unwrap())
    .bind(kind)
    .bind(stored.to_member.map(|member| member.parse::<i64>().unwrap()))
    .bind(bank_name)
    .bind(account)
    .bind(stored.status)
    .bind(stored.requested_at)
    .execute(remittance.database.pool())
    .await
    .unwrap();
    id.to_string()
}

async fn history_as(
    remittance: &Remittance,
    member: &str,
    signed_in_as: &str,
) -> (StatusCode, Value) {
    remittance
        .send(
            remittance
                .client()
                .get(format!("{}/remittance/{member}", remittance.service))
                .header(SITE, "true")
                .header(MEMBER, signed_in_as),
        )
        .await
}

fn now() -> OffsetDateTime {
    let now = OffsetDateTime::now_utc();
    now.replace_millisecond(now.millisecond()).unwrap()
}

#[tokio::test]
async fn a_member_reads_what_they_sent_and_what_reached_them_newest_first() {
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );
    let now = now();
    let ago = |seconds| now - Duration::seconds(seconds);
    let sent_to_member = insert(
        &remittance,
        Stored {
            from: &member,
            to_member: Some(&other),
            status: "COMPLETED",
            requested_at: ago(5),
        },
    )
    .await;
    let received = insert(
        &remittance,
        Stored {
            from: &other,
            to_member: Some(&member),
            status: "COMPLETED",
            requested_at: ago(4),
        },
    )
    .await;
    let sent_to_bank = insert(
        &remittance,
        Stored {
            from: &member,
            to_member: None,
            status: "FAILED",
            requested_at: ago(3),
        },
    )
    .await;
    insert(
        &remittance,
        Stored {
            from: &other,
            to_member: Some(&member),
            status: "REFUNDED",
            requested_at: ago(2),
        },
    )
    .await;
    insert(
        &remittance,
        Stored {
            from: &other,
            to_member: Some(&member),
            status: "FAILED",
            requested_at: ago(1),
        },
    )
    .await;

    let (status, history) = history_as(&remittance, &member, &member).await;

    assert_eq!(status, StatusCode::OK, "{history}");
    assert_eq!(
        ids_of(&history),
        [
            sent_to_bank.as_str(),
            received.as_str(),
            sent_to_member.as_str()
        ]
    );
    assert_eq!(
        history["remittances"][1]["fromMembershipId"],
        other.as_str()
    );
    assert_eq!(history["remittances"][1]["toMembershipId"], member.as_str());
    assert_eq!(history["remittances"][1]["amount"], 1000);
    assert_eq!(history["remittances"][1]["remittanceStatus"], "COMPLETED");
    assert_eq!(history["remittances"][1]["requestedAt"], text(ago(4)));
    assert_eq!(history["remittances"][0]["toBankName"], "Jay Bank");
    assert_eq!(history["remittances"][0]["toMembershipId"], Value::Null);
    assert_eq!(history["remittances"][1]["toBankName"], Value::Null);
}

#[tokio::test]
async fn answers_the_history_with_every_field_in_its_order() {
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );
    let requested_at = parse("2026-05-28T20:26:40.120Z").unwrap();
    let stored = insert(
        &remittance,
        Stored {
            from: &member,
            to_member: Some(&other),
            status: "COMPLETED",
            requested_at,
        },
    )
    .await;

    let history = remittance
        .client()
        .get(format!("{}/remittance/{member}", remittance.service))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();

    assert_eq!(
        history,
        format!(
            r#"{{"remittances":[{{"remittanceId":"{stored}","requestId":"history-{stored}","fromMembershipId":"{member}","remittanceType":0,"toMembershipId":"{other}","toBankName":null,"toBankAccountNumber":null,"amount":1000,"remittanceStatus":"COMPLETED","requestedAt":"2026-05-28T20:26:40.120Z"}}],"nextBefore":null}}"#
        )
    );
}

#[tokio::test]
async fn a_request_without_a_page_gets_the_newest_fifty_remittances_and_the_mark_of_the_next_page()
{
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );
    let now = now();
    let mut stored = Vec::new();
    for seconds_ago in (1..=51).rev() {
        stored.push(
            insert(
                &remittance,
                Stored {
                    from: &member,
                    to_member: Some(&other),
                    status: "COMPLETED",
                    requested_at: now - Duration::seconds(seconds_ago),
                },
            )
            .await,
        );
    }

    let (status, first) = history_as(&remittance, &member, &member).await;
    let mark = first["nextBefore"].as_str().unwrap();
    let (_, second) = page_as(&remittance, &member, &format!("before={mark}")).await;

    assert_eq!(status, StatusCode::OK, "{first}");
    let ids = ids_of(&first);
    assert_eq!(ids.len(), 50);
    assert_eq!(ids[0], stored[50]);
    assert_eq!(ids_of(&second), stored[..1]);
    assert_eq!(second["nextBefore"], Value::Null);
}

#[tokio::test]
async fn a_member_does_not_read_the_remittances_of_another_member() {
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );
    insert(
        &remittance,
        Stored {
            from: &member,
            to_member: Some(&other),
            status: "COMPLETED",
            requested_at: now(),
        },
    )
    .await;

    let (status, refused) =
        history_as(&remittance, &member, &remittance.jaypay.new_member_id()).await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error(&refused), "NOT_YOUR_MEMBERSHIP");
}

#[tokio::test]
async fn refuses_a_history_for_what_is_not_a_member_number() {
    let remittance = Remittance::start().await;

    let (status, refused) = remittance
        .send(
            remittance
                .client()
                .get(format!("{}/remittance/not-a-number", remittance.service)),
        )
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error(&refused), "INVALID_MEMBERSHIP_ID");
}

#[tokio::test]
async fn a_customer_does_not_send_the_money_of_another_member() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let signed_in = remittance.jaypay.member_with_balance(0);

    let (status, refused) = remittance
        .send(
            remittance
                .client()
                .post(format!("{}/remittance/request", remittance.service))
                .header("content-type", "application/json")
                .header(SITE, "true")
                .header(MEMBER, signed_in.as_str())
                .body(to_member(&request_id(), &sender, &signed_in, "1000")),
        )
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(error(&refused), "NOT_YOUR_MEMBERSHIP");
    assert!(remittance.jaypay.membership_calls().is_empty());
    assert!(remittance.jaypay.money_calls().is_empty());
    assert_eq!(remittance.jaypay.balance(&sender), 5000);
}

#[tokio::test]
async fn a_customer_sends_their_own_money() {
    let remittance = Remittance::start().await;
    let sender = remittance.jaypay.member_with_balance(5000);
    let receiver = remittance.jaypay.member_with_balance(0);

    let (status, remitted) = remittance
        .send(
            remittance
                .client()
                .post(format!("{}/remittance/request", remittance.service))
                .header("content-type", "application/json")
                .header(SITE, "true")
                .header(MEMBER, sender.as_str())
                .body(to_member(&request_id(), &sender, &receiver, "1000")),
        )
        .await;

    assert_eq!(status, StatusCode::OK, "{remitted}");
    assert_eq!(remittance.jaypay.balance(&receiver), 1000);
}

#[tokio::test]
async fn tells_a_caller_to_come_again_when_the_database_gives_no_connection() {
    let remittance = Remittance::start().await;
    let member = remittance.jaypay.new_member_id();
    remittance.postgres.container.stop().await.unwrap();

    let (status, failed) = remittance
        .send(
            remittance
                .client()
                .get(format!("{}/remittance/{member}", remittance.service)),
        )
        .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed["error"], "DATABASE_UNAVAILABLE");
}

async fn page_as(remittance: &Remittance, member: &str, query: &str) -> (StatusCode, Value) {
    remittance
        .send(
            remittance
                .client()
                .get(format!(
                    "{}/remittance/{member}?{query}",
                    remittance.service
                ))
                .header(SITE, "true")
                .header(MEMBER, member),
        )
        .await
}

fn ids_of(page: &Value) -> Vec<String> {
    page["remittances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| id(row).to_owned())
        .collect()
}

#[tokio::test]
async fn a_member_pages_their_remittances_newest_first_before_a_mark_that_tells_remittances_of_the_same_time()
 {
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );
    let now = now();
    let sent = |requested_at| Stored {
        from: &member,
        to_member: Some(&other),
        status: "COMPLETED",
        requested_at,
    };
    let oldest = insert(&remittance, sent(now - Duration::seconds(1))).await;
    let mut same_time = vec![
        insert(&remittance, sent(now)).await,
        insert(&remittance, sent(now)).await,
    ];
    same_time.sort();
    same_time.reverse();

    let (status, page) = page_as(&remittance, &member, "size=2").await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(ids_of(&page), same_time);
    let mark = page["nextBefore"].as_str().unwrap().to_owned();

    let (status, rest) = page_as(&remittance, &member, &format!("size=2&before={mark}")).await;
    assert_eq!(status, StatusCode::OK, "{rest}");
    assert_eq!(ids_of(&rest), [oldest]);
    assert_eq!(rest["nextBefore"], Value::Null);

    for refused in ["size=201", "before=7", "after=1.1", "before=1.not-a-uuid"] {
        let (status, body) = page_as(&remittance, &member, refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(error(&body), "INVALID_PAGE", "{refused}");
    }
}

#[tokio::test]
async fn a_new_remittance_gets_an_id_that_sorts_by_when_it_was_made() {
    let remittance = Remittance::start().await;
    let (member, other) = (
        remittance.jaypay.new_member_id(),
        remittance.jaypay.new_member_id(),
    );

    let made = remittance
        .remit(&to_member(&request_id(), &member, &other, "1000"))
        .await;

    let made_id = Uuid::parse_str(id(&made)).unwrap();
    assert_eq!(made_id.get_version_num(), 7, "{made}");
}
