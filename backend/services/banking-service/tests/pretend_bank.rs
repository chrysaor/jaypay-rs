mod support;

use banking_service::{
    adapter::bank::{
        PROCESSING_ACCOUNT_SUFFIX, PretendBank, REFUSAL_MESSAGE, REFUSED_ACCOUNT_SUFFIX,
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
    PretendBank::new(database)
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
