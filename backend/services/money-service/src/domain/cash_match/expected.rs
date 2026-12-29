use jaypay_common::bank_ids::{RECHARGE_PREFIX, REFUND_SUFFIX};

use crate::domain::{
    Account, AccountType, BatchStep, CONFIRMED_PREFIX, CREDIT_PREFIX, DEBIT_SUFFIX, Entry,
    PAID_AGAIN_BY, PAYOUT_PREFIX, canonical_number, credit, debit, debit_of_the_remittance,
    payout_batch::attempt_key, well_formed_request_id,
};

const TRANSFER_SUFFIX: &str = "-transfer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unnamed {
    FamilyNamesNoRequest,
    PayoutWithoutReservation,
}

impl Unnamed {
    pub fn name(self) -> &'static str {
        match self {
            Self::FamilyNamesNoRequest => "FAMILY_NAMES_NO_REQUEST",
            Self::PayoutWithoutReservation => "PAYOUT_WITHOUT_RESERVATION",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Posted<'a> {
    pub entry: &'a Entry,
    pub reserved_as: Option<&'a str>,
    pub refunds: Option<&'a str>,
    pub returned_as: Option<&'a str>,
}

pub fn payout_confirmed_by(entry_key: &str) -> Option<&str> {
    entry_key
        .strip_prefix(CONFIRMED_PREFIX)?
        .strip_prefix(PAYOUT_PREFIX)
        .filter(|payment_id| canonical_number(payment_id))
}

pub fn keys_of_confirmed_payouts_begin_with() -> String {
    format!("{CONFIRMED_PREFIX}{PAYOUT_PREFIX}")
}

pub fn request_of(posted: &Posted<'_>) -> Result<String, Unnamed> {
    let entry = posted.entry;
    let mut of_the_bank = entry
        .lines()
        .iter()
        .filter(|line| line.account.kind == AccountType::Bank);
    let (Some(bank), None) = (of_the_bank.next(), of_the_bank.next()) else {
        return Err(Unnamed::FamilyNamesNoRequest);
    };
    let Some(amount) = bank.amount.checked_abs() else {
        return Err(Unnamed::FamilyNamesNoRequest);
    };
    if payout_confirmed_by(entry.key())
        .is_some_and(|payment_id| confirms(entry, &Entry::payout_key(payment_id), amount))
    {
        return posted
            .reserved_as
            .map(str::to_owned)
            .ok_or(Unnamed::PayoutWithoutReservation);
    }
    of_a_top_up(posted, amount)
        .or_else(|| of_a_batch(posted, amount))
        .or_else(|| of_a_second_payout(entry, amount))
        .or_else(|| of_a_remittance(entry, amount))
        .ok_or(Unnamed::FamilyNamesNoRequest)
}

fn confirms(entry: &Entry, confirmed: &str, amount: i64) -> bool {
    entry.same_as(&Entry::of(
        &format!("{CONFIRMED_PREFIX}{confirmed}"),
        [
            debit(Account::bank_transfer_clearing(confirmed), amount),
            credit(Account::bank(), amount),
        ],
    ))
}

fn of_a_top_up(posted: &Posted<'_>, amount: i64) -> Option<String> {
    let entry = posted.entry;
    let owner_of = |kind: AccountType| {
        entry
            .lines()
            .iter()
            .find(|line| line.account.kind == kind)
            .map(|line| line.account.owner.as_str())
    };
    if let Some(id) = owner_of(AccountType::RechargeSuspense) {
        if !well_formed_request_id(id) {
            return None;
        }
        let is_one_of = |shapes: [Entry; 2]| shapes.iter().any(|shape| entry.same_as(shape));
        if is_one_of([
            Entry::recharge_held(id, amount),
            Entry::recharge_held_by_the_release_before(id, amount),
        ]) {
            return Some(format!("{RECHARGE_PREFIX}{id}"));
        }
        return is_one_of([
            Entry::recharge_released(id, amount),
            Entry::recharge_released_by_the_release_before(id, amount),
        ])
        .then(|| format!("{RECHARGE_PREFIX}{id}{REFUND_SUFFIX}"));
    }
    let id = entry.key();
    let member = owner_of(AccountType::Wallet)?;
    (well_formed_request_id(id)
        && posted.refunds.is_none()
        && debit_of_the_remittance(id).is_none()
        && entry.same_as(&Entry::bank_to_wallet(id, member, amount)))
    .then(|| format!("{RECHARGE_PREFIX}{id}"))
}

fn of_a_batch(posted: &Posted<'_>, amount: i64) -> Option<String> {
    let (step, batch_id) = Entry::bank_step_of_a_batch(posted.entry.key())?;
    let named = batch_id.to_string();
    match step {
        BatchStep::Movement => posted
            .entry
            .same_as(&Entry::batch_moved(&named, amount))
            .then(|| attempt_key(batch_id)),
        BatchStep::Return => posted
            .returned_as
            .filter(|_| posted.entry.same_as(&Entry::batch_returned(&named, amount)))
            .map(str::to_owned),
    }
}

fn of_a_second_payout(entry: &Entry, amount: i64) -> Option<String> {
    let (payment_id, transfer) = entry
        .key()
        .strip_prefix(CONFIRMED_PREFIX)?
        .strip_prefix(PAYOUT_PREFIX)?
        .split_once(PAID_AGAIN_BY)?;
    (canonical_number(payment_id)
        && well_formed_request_id(transfer)
        && entry.same_as(&Entry::paid_twice(payment_id, transfer, amount)))
    .then(|| transfer.to_owned())
}

fn of_a_remittance(entry: &Entry, amount: i64) -> Option<String> {
    let debited = entry.key().strip_prefix(CONFIRMED_PREFIX)?;
    let id = debited
        .strip_prefix(CREDIT_PREFIX)?
        .strip_suffix(DEBIT_SUFFIX)?;
    (!id.is_empty() && well_formed_request_id(id) && confirms(entry, debited, amount))
        .then(|| format!("{CREDIT_PREFIX}{id}{TRANSFER_SUFFIX}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Line;

    fn named(entry: &Entry) -> Result<String, Unnamed> {
        request_of(&Posted {
            entry,
            reserved_as: None,
            refunds: None,
            returned_as: None,
        })
    }

    fn names(entry: &Entry, request: &str) {
        assert_eq!(named(entry), Ok(request.to_owned()), "{}", entry.key());
    }

    fn names_none(entry: &Entry) {
        assert_eq!(
            named(entry),
            Err(Unnamed::FamilyNamesNoRequest),
            "{}",
            entry.key()
        );
    }

    fn confirmed_payout() -> Entry {
        Entry::payout("71", "5", 3000, 0)
            .confirmed_by_the_bank()
            .unwrap()
    }

    fn keyed(entry: &Entry, key: &str) -> Entry {
        Entry::found(key, entry.lines().to_vec()).unwrap()
    }

    #[test]
    fn a_top_up_names_its_charge_and_a_release_names_the_refund_of_the_charge() {
        names(&Entry::bank_to_wallet("r-1", "7", 700), "recharge-r-1");
        names(&Entry::recharge_held("r-1", 700), "recharge-r-1");
        names(
            &Entry::recharge_held_by_the_release_before("r-1", 700),
            "recharge-r-1",
        );
        names(&Entry::recharge_released("r-1", 700), "recharge-r-1-refund");
        names(
            &Entry::recharge_released_by_the_release_before("r-1", 700),
            "recharge-r-1-refund",
        );
        names(
            &Entry::bank_to_wallet("r-1-held", "7", 700),
            "recharge-r-1-held",
        );
    }

    #[test]
    fn a_confirmed_payout_names_only_the_attempt_it_was_reserved_for() {
        let entry = confirmed_payout();
        assert_eq!(named(&entry), Err(Unnamed::PayoutWithoutReservation));
        let reserved = Posted {
            entry: &entry,
            reserved_as: Some("settlement-71-2"),
            refunds: None,
            returned_as: None,
        };
        assert_eq!(request_of(&reserved), Ok("settlement-71-2".to_owned()));
        let other = Entry::recovered("settlement-71", 3000);
        assert_eq!(
            request_of(&Posted {
                entry: &other,
                ..reserved
            }),
            Err(Unnamed::FamilyNamesNoRequest)
        );
    }

    #[test]
    fn a_batch_names_its_attempt_and_its_return_names_the_request_of_the_bank() {
        const BATCH: &str = "0198a000-0000-7000-8000-000000000001";
        let moved = Entry::batch_moved(BATCH, 500);
        let returned = Entry::batch_returned(BATCH, 500);
        names(&moved, &format!("payout-batch-{BATCH}"));
        names_none(&returned);
        let told = |entry: &Entry| {
            request_of(&Posted {
                entry,
                reserved_as: None,
                refunds: None,
                returned_as: Some("back-7"),
            })
        };
        assert_eq!(told(&returned), Ok("back-7".to_owned()));
        for (entry, key) in [
            (&returned, moved.key()),
            (&moved, returned.key()),
            (&moved, "confirmed:payout-batch:71"),
            (
                &moved,
                "confirmed:payout-batch:0198A000-0000-7000-8000-000000000001",
            ),
            (
                &moved,
                "confirmed:payout-batch:0198a000-0000-7000-8000-000000000002",
            ),
        ] {
            let entry = keyed(entry, key);
            assert_eq!(told(&entry), Err(Unnamed::FamilyNamesNoRequest), "{key}");
        }
    }

    #[test]
    fn a_payout_paid_again_and_a_confirmed_remittance_name_their_own_transfers() {
        names(
            &Entry::paid_twice("71", "settlement-71", 3000),
            "settlement-71",
        );
        names(
            &Entry::wallet_to_bank_transfer("remittance-a-decrease", "7", 500)
                .confirmed_by_the_bank()
                .unwrap(),
            "remittance-a-transfer",
        );
    }

    #[test]
    fn a_family_without_a_request_of_the_bank_names_none() {
        let bank = |amount| Line {
            account: Account::bank(),
            amount,
        };
        let wallet = |amount| Line {
            account: Account::wallet("7"),
            amount,
        };
        for entry in [
            Entry::wallet_to_bank("remittance-a-decrease", "7", 500),
            Entry::bank_to_wallet("remittance-a-increase", "7", 500),
            Entry::wallet_to_bank("withdrawal", "7", 500),
            Entry::recovered("settlement-71", 3000),
            confirmed_payout().reversed_as("returned:payout:71"),
            Entry::wallet_to_bank_transfer("other", "7", 500)
                .confirmed_by_the_bank()
                .unwrap(),
            Entry::adjustment("adjustment:1", vec![bank(5), wallet(-5)]).unwrap(),
            Entry::found("opening:7", vec![bank(5), wallet(-5)]).unwrap(),
            Entry::found("two", vec![bank(5), bank(4), wallet(-9)]).unwrap(),
        ] {
            names_none(&entry);
        }
        let refund = Entry::wallet_to_bank("withdrawal", "7", 500).reversed_as("back");
        assert_eq!(
            request_of(&Posted {
                entry: &refund,
                reserved_as: None,
                refunds: Some("withdrawal"),
                returned_as: None,
            }),
            Err(Unnamed::FamilyNamesNoRequest)
        );
    }

    #[test]
    fn a_key_of_a_family_with_the_lines_of_another_names_none() {
        let top_up = Entry::bank_to_wallet("r-1", "7", 700);
        for key in [
            "held:r-1",
            "released:r-1",
            "confirmed:payout:71",
            "confirmed:payout:71:again:settlement-71",
            "confirmed:remittance-a-decrease",
        ] {
            names_none(&keyed(&top_up, key));
        }
        let held = Entry::recharge_held("r-1", 700);
        for key in ["held:r-2", "r-1", "released:r-1"] {
            names_none(&keyed(&held, key));
        }
        names_none(&keyed(&confirmed_payout(), "confirmed:payout:72"));
        names_none(&keyed(&confirmed_payout(), "confirmed:payout:071"));
    }
}
