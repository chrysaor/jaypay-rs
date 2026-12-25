mod support;

use banking_service::{
    adapter::bank::{
        PROCESSING_ACCOUNT_SUFFIX, PretendBank, REFUSAL_MESSAGE, REFUSED_ACCOUNT_SUFFIX,
        UNCANCELLABLE_ACCOUNT_SUFFIX,
    },
    application::{Bank, BankAnswer},
    domain::{BankDecision, BankLookup, BankTransfer, Refusal, RefusalCode},
};
use support::{COMPANY_BANK_ACCOUNT_NUMBER, COMPANY_BANK_NAME, Postgres, new_request_id};

fn to(request_id: &str, account: &str) -> BankTransfer {
    BankTransfer {
        request_id: request_id.to_owned(),
        from_bank_name: Some(COMPANY_BANK_NAME.to_owned()),
        from_bank_account_number: Some(COMPANY_BANK_ACCOUNT_NUMBER.to_owned()),
        to_bank_name: Some("KB".to_owned()),
        to_bank_account_number: Some(account.to_owned()),
        amount: 1000,
    }
}

async fn started(postgres: &Postgres) -> PretendBank {
    let database = postgres.database().await;
    database.migrate(postgres.migrations()).await.unwrap();
    PretendBank::new(database, crate::support::business_zone())
}

#[tokio::test]
async fn the_pretend_bank_still_knows_what_it_received_after_it_starts_again() {
    let postgres = Postgres::start().await;
    let landed = new_request_id();
    let refused = new_request_id();
    let processing = new_request_id();
    let before = started(&postgres).await;
    assert_eq!(before.send(&to(&landed, "1")).await, BankAnswer::Accepted);
    before
        .send(&to(&refused, &format!("2{REFUSED_ACCOUNT_SUFFIX}")))
        .await;
    before
        .send(&to(&processing, &format!("3{PROCESSING_ACCOUNT_SUFFIX}")))
        .await;
    drop(before);

    let after = started(&postgres).await;

    assert_eq!(
        after.inquire(&landed).await.map(|lookup| lookup.name()),
        Some("LANDED")
    );
    assert_eq!(
        after.inquire(&refused).await,
        Some(BankLookup::Received {
            decision: BankDecision::Refused(Refusal {
                code: RefusalCode::Other,
                message: REFUSAL_MESSAGE.to_owned(),
            }),
            money_moved: false,
        })
    );
    assert_eq!(
        after.inquire(&processing).await.map(|lookup| lookup.name()),
        Some("STILL_PROCESSING")
    );
    assert_eq!(
        after.inquire(&new_request_id()).await,
        Some(BankLookup::NeverReceived)
    );
    assert_eq!(after.send(&to(&landed, "1")).await, BankAnswer::Accepted);
}

#[tokio::test]
async fn the_pretend_bank_cancels_what_it_has_not_moved_and_answers_what_it_settled_or_cannot_cancel()
 {
    let postgres = Postgres::start().await;
    let bank = started(&postgres).await;
    let processing = new_request_id();
    let uncancellable = new_request_id();
    let landed = new_request_id();
    let refused = new_request_id();
    let unknown = new_request_id();
    bank.send(&to(&processing, &format!("1{PROCESSING_ACCOUNT_SUFFIX}")))
        .await;
    bank.send(&to(
        &uncancellable,
        &format!("2{UNCANCELLABLE_ACCOUNT_SUFFIX}"),
    ))
    .await;
    bank.send(&to(&landed, "3")).await;
    bank.send(&to(&refused, &format!("4{REFUSED_ACCOUNT_SUFFIX}")))
        .await;

    let name = |lookup: Option<BankLookup>| lookup.map(|lookup| lookup.name());
    assert_eq!(name(bank.cancel(&processing).await), Some("CANCELLED"));
    assert_eq!(name(bank.inquire(&processing).await), Some("CANCELLED"));
    assert_eq!(name(bank.cancel(&uncancellable).await), None);
    assert_eq!(
        name(bank.inquire(&uncancellable).await),
        Some("STILL_PROCESSING")
    );
    assert_eq!(name(bank.cancel(&landed).await), Some("LANDED"));
    assert_eq!(name(bank.cancel(&refused).await), Some("REFUSED"));
    assert_eq!(name(bank.cancel(&unknown).await), Some("CANCELLED"));
    assert!(matches!(
        bank.send(&to(&unknown, "5")).await,
        BankAnswer::Refused(_)
    ));
    assert_eq!(name(bank.inquire(&unknown).await), Some("CANCELLED"));
    assert!(matches!(
        bank.send(&to(&processing, &format!("1{PROCESSING_ACCOUNT_SUFFIX}")))
            .await,
        BankAnswer::Refused(_)
    ));
}
