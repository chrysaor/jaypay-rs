use super::{Money, PayoutObligation, approve_limit, new_member};
use banking_service::{
    adapter::persistence::PgBanking,
    application::Accounts,
    domain::{ChangedBy, Registration},
};
use jaypay_common::{database::Database, metrics::Metrics};
use money_service::adapter::payout_reservation::Prepared;

pub(super) async fn register(bank: &Database, merchant: &str) -> i64 {
    PgBanking::new(
        bank.clone(),
        Metrics::default().gauge("refused_but_moved", "Refused transfers that moved"),
    )
    .add(
        &Registration {
            membership_id: Some(merchant.to_owned()),
            bank_name: Some("KB bank".to_owned()),
            bank_account_number: Some(new_member()),
        },
        &ChangedBy::Member,
    )
    .await
    .unwrap()
    .registered_bank_account_id
}

pub(super) fn attempt<'a>(
    payout: &PayoutObligation,
    account_id: i64,
    key: &'a str,
) -> Prepared<'a> {
    Prepared {
        payment_id: payout.payment_id.parse().unwrap(),
        merchant_id: payout.merchant_id.parse().unwrap(),
        account_id,
        amount: payout.owed.checked_sub(payout.offset).unwrap(),
        currency: "KRW",
        attempt_key: key,
    }
}

pub(super) async fn limits(money: &Money, payout: &PayoutObligation) {
    approve_limit(money, None, 1).await;
    approve_limit(money, Some(&payout.merchant_id), 1).await;
}
