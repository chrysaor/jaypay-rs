use jaypay_common::bank_ids::{RECHARGE_PREFIX, REFUND_SUFFIX};

use super::expected::Posted;
use crate::domain::{
    AccountType, CREDIT_PREFIX, CURRENCY, ChangeStatus, ChangeType, DEBIT_SUFFIX, Entry,
    checkpoint::PostingXid, debit_of_the_remittance, well_formed_request_id,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    MemberRemittanceReceived,
    MemberRemittanceRefunded,
    HeldTopUpCredited,
    TopUpRefundedBeforeAnyEntry,
    HoldReleasedAfterItsRefund,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::MemberRemittanceReceived => "MEMBER_REMITTANCE_RECEIVED",
            Self::MemberRemittanceRefunded => "MEMBER_REMITTANCE_REFUNDED",
            Self::HeldTopUpCredited => "HELD_TOP_UP_CREDITED",
            Self::TopUpRefundedBeforeAnyEntry => "TOP_UP_REFUNDED_BEFORE_ANY_ENTRY",
            Self::HoldReleasedAfterItsRefund => "HOLD_RELEASED_AFTER_ITS_REFUND",
        }
    }

    pub fn confirmed(self) -> ChangeStatus {
        match self {
            Self::MemberRemittanceReceived
            | Self::MemberRemittanceRefunded
            | Self::HeldTopUpCredited => ChangeStatus::Succeeded,
            Self::TopUpRefundedBeforeAnyEntry | Self::HoldReleasedAfterItsRefund => {
                ChangeStatus::Failed
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    AnotherBusiness,
    NotZero,
    AnotherCurrency,
    AnotherShape,
    NotFinal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    TopUp,
    Credit,
    DebitToBank,
    Refund,
}

#[derive(Clone, Copy, Debug)]
pub struct Commanded<'a> {
    pub asked: Option<Asked>,
    pub result: &'a str,
    pub entry_keys: &'a [String],
}

#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    pub request_id: &'a str,
    pub membership_id: &'a str,
    pub change_type: Option<ChangeType>,
    pub status: Option<ChangeStatus>,
    pub amount: i64,
    pub refunds: Option<&'a str>,
    pub command: Option<Commanded<'a>>,
}

#[derive(Clone, Copy, Debug)]
pub struct Leg<'a> {
    pub entry: &'a Entry,
    pub amount: i64,
    pub currency: &'a str,
    pub xid: Option<PostingXid>,
}

#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub request_id: &'a str,
    pub amount: i64,
    pub currency: &'a str,
}

pub fn key_of_an_entry(posted: &Posted<'_>) -> Option<String> {
    let entry = posted.entry;
    let held_for = entry
        .lines()
        .iter()
        .filter(|line| line.account.kind == AccountType::RechargeSuspense)
        .map(|line| line.account.owner.as_str())
        .filter(|top_up| !top_up.trim().is_empty())
        .min();
    if let Some(top_up) = held_for {
        return Some(top_up.to_owned());
    }
    if let Some(refunded) = posted.refunds {
        return remittance_of_the_debit(refunded).map(|_| refunded.to_owned());
    }
    debit_of_the_remittance(entry.key())
        .or_else(|| well_formed_request_id(entry.key()).then(|| entry.key().to_owned()))
}

pub fn key_of_a_line(request_id: &str) -> Option<String> {
    let top_up = top_up_charged_as(request_id)?;
    Some(
        match top_up
            .strip_suffix(REFUND_SUFFIX)
            .filter(|charged| !charged.is_empty())
        {
            Some(charged) => format!("{RECHARGE_PREFIX}{charged}"),
            None => request_id.to_owned(),
        },
    )
}

pub fn top_up_charged_as(request_id: &str) -> Option<&str> {
    request_id
        .strip_prefix(RECHARGE_PREFIX)
        .filter(|top_up| !top_up.is_empty())
}

pub fn refund_of_the_charge(request_id: &str) -> String {
    format!("{request_id}{REFUND_SUFFIX}")
}

pub fn remittance_of_the_debit(request_id: &str) -> Option<&str> {
    request_id
        .strip_prefix(CREDIT_PREFIX)?
        .strip_suffix(DEBIT_SUFFIX)
        .filter(|remittance| !remittance.is_empty())
}

pub fn held_as(top_up: &str, amount: i64) -> [Entry; 2] {
    [
        Entry::recharge_held(top_up, amount),
        Entry::recharge_held_by_the_release_before(top_up, amount),
    ]
}

pub fn released_as(top_up: &str, amount: i64) -> [Entry; 2] {
    [
        Entry::recharge_released(top_up, amount),
        Entry::recharge_released_by_the_release_before(top_up, amount),
    ]
}

pub fn entry_keys_of_a_top_up(top_up: &str) -> Vec<String> {
    held_as(top_up, 1)
        .iter()
        .chain(&released_as(top_up, 1))
        .map(|entry| entry.key().to_owned())
        .chain([top_up.to_owned()])
        .collect()
}

fn moves_nothing(first: i64, second: i64) -> bool {
    first != 0 && first.checked_add(second) == Some(0)
}

fn names(command: &Commanded<'_>, key: &str) -> bool {
    command.entry_keys.iter().any(|named| named == key)
}

fn ended_as(
    record: &Record<'_>,
    command: &Commanded<'_>,
    status: ChangeStatus,
    keys: &[&str],
) -> bool {
    record.status == Some(status)
        && command.result == status.name()
        && keys.iter().all(|key| names(command, key))
}

fn read<'a, 'b>(record: Option<&'b Record<'a>>) -> Result<(&'b Record<'a>, Commanded<'a>), Open> {
    let record = record.ok_or(Open::NotFinal)?;
    Ok((record, record.command.ok_or(Open::NotFinal)?))
}

fn shaped_like<'a>(shapes: &'a [Entry; 2], leg: &Leg<'_>) -> Result<&'a Entry, Open> {
    shapes
        .iter()
        .find(|shape| shape.key() == leg.entry.key())
        .ok_or(Open::AnotherBusiness)
}

fn in_the_currency(currencies: [&str; 2]) -> Result<(), Open> {
    if currencies.iter().all(|currency| *currency == CURRENCY) {
        Ok(())
    } else {
        Err(Open::AnotherCurrency)
    }
}

fn adding_up_to_nothing(first: i64, second: i64) -> Result<(), Open> {
    if moves_nothing(first, second) {
        Ok(())
    } else {
        Err(Open::NotZero)
    }
}

pub fn remittance(
    debit: &Leg<'_>,
    of_the_debit: Option<&Record<'_>>,
    credit: &Leg<'_>,
    of_the_credit: Option<&Record<'_>>,
) -> Result<Kind, Open> {
    let (debited, asked_to_debit) = read(of_the_debit)?;
    let (credited, asked_to_credit) = read(of_the_credit)?;
    let (debit_key, credit_key) = (debit.entry.key(), credit.entry.key());
    if remittance_of_the_debit(debit_key).is_none()
        || debited.request_id != debit_key
        || credited.request_id != credit_key
    {
        return Err(Open::AnotherBusiness);
    }
    let kind = match credited.refunds {
        Some(refunded) if refunded == debit_key => Kind::MemberRemittanceRefunded,
        None if debit_of_the_remittance(credit_key).as_deref() == Some(debit_key) => {
            Kind::MemberRemittanceReceived
        }
        _ => return Err(Open::AnotherBusiness),
    };
    in_the_currency([debit.currency, credit.currency])?;
    adding_up_to_nothing(debit.amount, credit.amount)?;
    let debited_as = Entry::wallet_to_bank(debit_key, debited.membership_id, debited.amount);
    let (credited_as, asked) = match kind {
        Kind::MemberRemittanceRefunded => (debited_as.reversed_as(credit_key), Asked::Refund),
        _ => (
            Entry::bank_to_wallet(credit_key, credited.membership_id, credited.amount),
            Asked::Credit,
        ),
    };
    let shaped = debited.change_type == Some(ChangeType::Decrease)
        && asked_to_debit.asked == Some(Asked::DebitToBank)
        && debit.entry.same_as(&debited_as)
        && debit.amount.checked_neg() == Some(debited.amount)
        && credited.change_type == Some(ChangeType::Increase)
        && asked_to_credit.asked == Some(asked)
        && credit.entry.same_as(&credited_as)
        && credit.amount == credited.amount
        && (kind == Kind::MemberRemittanceReceived
            || credited.membership_id == debited.membership_id);
    if !shaped {
        return Err(Open::AnotherShape);
    }
    if !ended_as(
        debited,
        &asked_to_debit,
        ChangeStatus::Succeeded,
        &[debit_key],
    ) || !ended_as(
        credited,
        &asked_to_credit,
        ChangeStatus::Succeeded,
        &[credit_key],
    ) {
        return Err(Open::NotFinal);
    }
    Ok(kind)
}

pub fn held_top_up(
    released: &Leg<'_>,
    credit: &Leg<'_>,
    top_up: Option<&Record<'_>>,
) -> Result<Kind, Open> {
    let (top_up, command) = read(top_up)?;
    let id = top_up.request_id;
    let shapes = released_as(id, top_up.amount);
    let released_as = shaped_like(&shapes, released)?;
    if credit.entry.key() != id {
        return Err(Open::AnotherBusiness);
    }
    in_the_currency([released.currency, credit.currency])?;
    adding_up_to_nothing(released.amount, credit.amount)?;
    let shaped = top_up.change_type == Some(ChangeType::Increase)
        && command.asked == Some(Asked::TopUp)
        && released.entry.same_as(released_as)
        && credit.entry.same_as(&Entry::bank_to_wallet(
            id,
            top_up.membership_id,
            top_up.amount,
        ))
        && credit.amount == top_up.amount
        && released.xid.is_some()
        && released.xid == credit.xid;
    if !shaped {
        return Err(Open::AnotherShape);
    }
    if !ended_as(
        top_up,
        &command,
        ChangeStatus::Succeeded,
        &[released_as.key(), id],
    ) {
        return Err(Open::NotFinal);
    }
    Ok(Kind::HeldTopUpCredited)
}

pub fn refunded_top_up(
    charge: &Said<'_>,
    refund: &Said<'_>,
    top_up: Option<&Record<'_>>,
    entries_of_the_top_up: usize,
) -> Result<Kind, Open> {
    let (top_up, command) = read(top_up)?;
    if top_up_charged_as(charge.request_id) != Some(top_up.request_id)
        || refund.request_id != refund_of_the_charge(charge.request_id)
    {
        return Err(Open::AnotherBusiness);
    }
    in_the_currency([charge.currency, refund.currency])?;
    adding_up_to_nothing(charge.amount, refund.amount)?;
    let shaped = top_up.change_type == Some(ChangeType::Increase)
        && command.asked == Some(Asked::TopUp)
        && charge.amount > 0
        && charge.amount == top_up.amount;
    if !shaped {
        return Err(Open::AnotherShape);
    }
    if !ended_as(top_up, &command, ChangeStatus::Failed, &[])
        || !command.entry_keys.is_empty()
        || entries_of_the_top_up != 0
    {
        return Err(Open::NotFinal);
    }
    Ok(Kind::TopUpRefundedBeforeAnyEntry)
}

pub fn late_hold(
    held: &Leg<'_>,
    released: &Leg<'_>,
    top_up: Option<&Record<'_>>,
    its_refund_is_paired: bool,
) -> Result<Kind, Open> {
    let (top_up, command) = read(top_up)?;
    let id = top_up.request_id;
    let (held_shapes, released_shapes) =
        (held_as(id, top_up.amount), released_as(id, top_up.amount));
    let held_as = shaped_like(&held_shapes, held)?;
    let released_as = shaped_like(&released_shapes, released)?;
    in_the_currency([held.currency, released.currency])?;
    adding_up_to_nothing(held.amount, released.amount)?;
    let shaped = top_up.change_type == Some(ChangeType::Increase)
        && command.asked == Some(Asked::TopUp)
        && held.entry.same_as(held_as)
        && released.entry.same_as(released_as)
        && held.amount == top_up.amount;
    if !shaped {
        return Err(Open::AnotherShape);
    }
    if !ended_as(
        top_up,
        &command,
        ChangeStatus::Failed,
        &[held_as.key(), released_as.key()],
    ) || names(&command, id)
        || !its_refund_is_paired
    {
        return Err(Open::NotFinal);
    }
    Ok(Kind::HoldReleasedAfterItsRefund)
}

#[cfg(test)]
mod tests;
