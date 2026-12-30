use super::{
    Control, Money, PRICE, PayoutObligation, approve_limit,
    bank_binding::{attempt, register},
    control, enforcing,
    first_grant::{BEFORE_RESERVATION, BUDGET_LOCK, overlap},
    grant_identity::identity,
    lift_the_stop, new_member, posted, recorded_usage, stop_every_payout,
    verification::{BUDGET, SLOT, checked_pass, rounds},
};
use axum::http::HeaderMap;
use jaypay_common::{database::Database, service_identity::Verifier};
use money_service::{
    adapter::payout_reservation::{Closing, Grant, Prepared, close_single_grants, grant},
    application::PayoutRounds,
};

struct Asked {
    money: Money,
    payout: PayoutObligation,
    account: i64,
    key: String,
    verifier: Verifier,
    headers: HeaderMap,
}

impl Asked {
    async fn new() -> Self {
        let money = enforcing().await;
        let bank = money.postgres.banking_database().await;
        let mut payout = posted(&money, &new_member()).await;
        payout.control_revision =
            sqlx::query_scalar("SELECT control_revision FROM payout_obligation WHERE entry_key=$1")
                .bind(&payout.entry_key)
                .fetch_one(money.database.pool())
                .await
                .unwrap();
        approve_limit(&money, None, 2).await;
        approve_limit(&money, Some(&payout.merchant_id), 2).await;
        let account = register(&bank, &payout.merchant_id).await;
        let (verifier, headers) = identity().await;
        Self {
            money,
            payout,
            account,
            key: new_member(),
            verifier,
            headers,
        }
    }

    async fn grant_on(&self, database: &Database, seen: Control) -> Grant {
        let request = attempt(&self.payout, self.account, &self.key);
        grant(
            database,
            seen,
            &self.payout,
            &request,
            &self.verifier,
            &self.headers,
        )
        .await
        .unwrap()
    }

    async fn grant(&self, seen: Control) -> Grant {
        self.grant_on(&self.money.database, seen).await
    }

    async fn reserved(&self) -> Control {
        let seen = control(&self.money).await;
        assert_eq!(self.grant(seen).await, Grant::GrantedNow);
        seen
    }

    async fn charged_once(&self) {
        assert_eq!(recorded_usage(&self.money).await, (1, PRICE));
        let charged: (i64, i64) = sqlx::query_as(
            "SELECT count(*), coalesce(sum(sent), 0)::bigint FROM payout_reservation r
             JOIN payout_budget_limit b ON b.merchant_id IS NULL AND b.round_id = r.round_id",
        )
        .fetch_one(self.money.database.pool())
        .await
        .unwrap();
        assert!(charged.0 <= 1 && charged.1 <= PRICE, "{charged:?}");
    }
}

const CLOSURE_ROW: &str = "INSERT INTO single_payout_grant_closure ";
const REFUSED_BY_THE_CLOSURE: &str = "SELECT refused::text || ' ' || coalesce(last_refused_attempt_key, '') \
     FROM single_payout_grant_closure";

fn cutover() -> Closing<'static> {
    Closing {
        staff: "operator-kim",
        reason_code: "CUTOVER",
        reason: "The payouts leave in batches from now on",
        reference: Some("cutover-1073"),
        service: "payment-service",
    }
}

async fn closes(database: &Database) -> time::OffsetDateTime {
    close_single_grants(database, &cutover()).await.unwrap()
}

async fn refused_by_the_closure(money: &Money) -> Vec<String> {
    sqlx::query_scalar(REFUSED_BY_THE_CLOSURE)
        .fetch_all(money.database.pool())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn no_single_payout_is_granted_after_the_closure_and_the_refusal_is_counted() {
    let asked = Asked::new().await;
    let seen = control(&asked.money).await;

    closes(&asked.money.database).await;

    assert_eq!(asked.grant(seen).await, Grant::Refused);
    assert_eq!(asked.grant(seen).await, Grant::Refused);
    assert_eq!(recorded_usage(&asked.money).await, (0, 0));
    assert_eq!(
        refused_by_the_closure(&asked.money).await,
        [format!("2 {}", asked.key)]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_reservation_of_before_the_closure_is_only_inquired_about_and_never_granted_again()
{
    let asked = Asked::new().await;
    let seen = asked.reserved().await;

    closes(&asked.money.database).await;

    assert_eq!(asked.grant(seen).await, Grant::InquireOnly);
    asked.charged_once().await;
    assert_eq!(refused_by_the_closure(&asked.money).await, ["0 "]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closure_waits_for_a_grant_under_way_which_is_kept_and_the_next_is_refused() {
    let asked = Asked::new().await;
    let seen = control(&asked.money).await;
    let peer = asked.money.postgres.database().await;

    let (granted, _) = overlap(
        &asked.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        asked.grant(seen),
        closes(&peer),
    )
    .await;

    assert_eq!(granted, Grant::GrantedNow);
    assert_eq!(asked.grant(seen).await, Grant::InquireOnly);
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_that_waits_for_a_closure_under_way_is_refused() {
    let asked = Asked::new().await;
    let seen = control(&asked.money).await;
    let peer = asked.money.postgres.database().await;

    let (_, granted) = overlap(
        &asked.money,
        (
            "LOCK TABLE single_payout_grant_closure IN SHARE MODE",
            CLOSURE_ROW,
        ),
        BUDGET_LOCK,
        closes(&peer),
        asked.grant(seen),
    )
    .await;

    assert_eq!(granted, Grant::Refused);
    assert_eq!(recorded_usage(&asked.money).await, (0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_closure_is_kept_when_two_instances_close() {
    let asked = Asked::new().await;
    let peer = asked.money.postgres.database().await;

    let first = closes(&asked.money.database).await;
    let second = closes(&peer).await;

    assert_eq!(first, second);
    assert_eq!(refused_by_the_closure(&asked.money).await, ["0 "]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_request_asked_twice_is_granted_twice_for_one_reservation_and_one_charge() {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    assert_eq!(
        asked.grant(seen).await,
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_instances_asking_at_once_are_both_granted_the_one_reservation() {
    let asked = Asked::new().await;
    let seen = control(&asked.money).await;
    let peer = asked.money.postgres.database().await;
    let (first, second) = overlap(
        &asked.money,
        BEFORE_RESERVATION,
        BUDGET_LOCK,
        asked.grant(seen),
        asked.grant_on(&peer, seen),
    )
    .await;
    assert_eq!(first, Grant::GrantedNow);
    assert_eq!(
        second,
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grant_whose_answer_was_lost_waits_for_the_lift_and_keeps_the_revision_of_its_reservation()
 {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    let stop = stop_every_payout(&asked.money).await;
    let stopped = control(&asked.money).await;
    assert_ne!(stopped, seen);
    for observed in [seen, stopped] {
        assert_eq!(asked.grant(observed).await, Grant::Refused);
    }
    lift_the_stop(&asked.money, &stop).await;
    let lifted = control(&asked.money).await;
    assert!(lifted.revision > stopped.revision);
    for older in [seen, stopped] {
        assert_eq!(asked.grant(older).await, Grant::Refused);
    }
    assert_eq!(
        asked.grant(lifted).await,
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_reservation_is_not_granted_again_while_a_run_decides() {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    let store = asked.money.reconciliations.store();
    let claim = store
        .claim_deciding_slot(SLOT, BUDGET)
        .await
        .unwrap()
        .unwrap();
    let deciding = control(&asked.money).await;
    for observed in [seen, deciding] {
        assert_eq!(asked.grant(observed).await, Grant::Refused);
    }
    checked_pass(store, &claim).await;
    assert!(store.publish_deciding_round(claim.run_id).await.unwrap());
    assert_eq!(rounds(&asked.money).await, [2, 2]);
    assert_eq!(asked.grant(deciding).await, Grant::Refused);
    assert_eq!(
        asked.grant(control(&asked.money).await).await,
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    assert_eq!(recorded_usage(&asked.money).await, (1, PRICE));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_reservation_of_another_incarnation_is_not_granted_again() {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    asked
        .money
        .execute("UPDATE payout_control SET incarnation = gen_random_uuid()")
        .await;
    let restored = control(&asked.money).await;
    assert_eq!(restored.revision, seen.revision);
    for observed in [seen, restored] {
        assert_eq!(asked.grant(observed).await, Grant::Refused);
    }
    asked
        .money
        .execute("UPDATE payout_obligation SET control_incarnation = (SELECT incarnation FROM payout_control)")
        .await;
    assert_eq!(asked.grant(restored).await, Grant::Refused);
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_reservation_is_not_granted_again_to_an_older_revision() {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    asked
        .money
        .execute("UPDATE payout_control SET revision = revision + 1, changed_at = now()")
        .await;
    assert_eq!(asked.grant(seen).await, Grant::Refused);
    assert_eq!(
        asked.grant(control(&asked.money).await).await,
        Grant::GrantedAgain {
            control_revision: seen.revision
        }
    );
    asked.charged_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_account_amount_or_key_is_refused_beside_an_open_reservation() {
    let asked = Asked::new().await;
    let seen = asked.reserved().await;
    let other_key = new_member();
    let request = attempt(&asked.payout, asked.account, &asked.key);
    for changed in [
        Prepared {
            payment_id: request.payment_id,
            merchant_id: request.merchant_id,
            account_id: request.account_id + 1,
            amount: request.amount,
            currency: request.currency,
            attempt_key: request.attempt_key,
        },
        Prepared {
            payment_id: request.payment_id,
            merchant_id: request.merchant_id,
            account_id: request.account_id,
            amount: request.amount,
            currency: request.currency,
            attempt_key: &other_key,
        },
    ] {
        assert_eq!(
            grant(
                &asked.money.database,
                seen,
                &asked.payout,
                &changed,
                &asked.verifier,
                &asked.headers
            )
            .await
            .unwrap(),
            Grant::Refused
        );
    }
    asked.charged_once().await;
}
