mod support;

use payment_service::application::SettlementRun;
use support::{Payment, Unleased, batches::tokyo, test_policy};

const RUNS_OF_A_DAY: usize = 5;

#[tokio::test(flavor = "multi_thread")]
async fn settlement_pays_a_day_without_the_members_and_the_keys_and_the_sender_of_the_webhooks() {
    let service = Payment::start().await;
    let merchant = service.merchant_with_account("jaybank", "100-1").await;
    let payments = [
        service.paid(&merchant, 9700).await,
        service.paid(&merchant, 4700).await,
    ];
    let settlement = service.settlement_of_another_instance(test_policy());

    service.the_next_payout_day_begins().await;
    let mut runs = Vec::new();
    for _ in 0..RUNS_OF_A_DAY {
        runs.push(
            settlement
                .pay_merchants_by_batch(&tokyo(), &Unleased)
                .await
                .unwrap(),
        );
    }

    assert_eq!(runs[0], SettlementRun::PaidOut);
    assert_eq!(runs[RUNS_OF_A_DAY - 1], SettlementRun::NothingToPay);
    for payment in payments {
        assert_eq!(service.status_of(payment).await, "SETTLED");
    }
    service.jaypay.with(|ledger| {
        assert_eq!(ledger.sent, ["100-1:14400 SUCCEEDED"]);
        assert_eq!(ledger.membership_calls, Vec::<String>::new());
    });
}
