use std::collections::{BTreeMap, BTreeSet};

use time::OffsetDateTime;

use super::{Payment, PaymentStatus};

mod controls;

pub use controls::Controls;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Boundary {
    pub cutoff: OffsetDateTime,
    pub generation: u64,
    pub watermark: u64,
}

pub struct Page<'a, T> {
    pub boundary: Boundary,
    pub number: usize,
    pub items: &'a [T],
}

pub struct Manifest<'a, T> {
    pub controls: &'a Controls,
    pub boundary: Boundary,
    pub page_count: usize,
    pub item_count: usize,
    pub pages: &'a [Page<'a, T>],
}

pub struct Entry {
    pub key: String,
    pub merchant: String,
    pub lines: Vec<Line>,
}

pub struct Line {
    pub account: String,
    pub owner: String,
    pub currency: String,
    pub amount: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Incomplete;

#[derive(Debug, PartialEq, Eq)]
pub enum Finding {
    Missing,
    Unexpected,
    Mismatch,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub matched: usize,
    pub pending: BTreeSet<String>,
    pub findings: BTreeMap<String, Finding>,
}

impl<T> Manifest<'_, T> {
    fn items(&self) -> Result<impl Iterator<Item = &T> + Clone, Incomplete> {
        if self.boundary.generation == 0
            || self.boundary.watermark == 0
            || self.page_count == 0
            || self.pages.len() != self.page_count
        {
            return Err(Incomplete);
        }
        let mut seen = BTreeSet::new();
        let mut count = 0_usize;
        for page in self.pages {
            if page.boundary != self.boundary
                || !(1..=self.page_count).contains(&page.number)
                || !seen.insert(page.number)
                || (self.page_count > 1 && page.items.is_empty())
            {
                return Err(Incomplete);
            }
            count = count.checked_add(page.items.len()).ok_or(Incomplete)?;
        }
        if count != self.item_count {
            return Err(Incomplete);
        }
        Ok(self.pages.iter().flat_map(|page| page.items))
    }
}

impl Entry {
    fn matches(&self, payment: &Payment) -> bool {
        let request = &payment.request;
        let merchant = request.merchant.as_str();
        let expected = [
            ("WALLET", request.payer.as_str(), request.price.amount()),
            ("MERCHANT_PAYABLES", merchant, -payment.charge.payout),
            ("FEE_REVENUE", "", -payment.charge.fee),
        ];
        let mut nonzero = expected.into_iter().filter(|(_, _, amount)| *amount != 0);
        self.merchant == merchant
            && self.lines.len() == nonzero.clone().count()
            && nonzero.all(|(account, owner, amount)| {
                self.lines.iter().any(|line| {
                    line.account == account
                        && line.owner == owner
                        && line.amount == amount
                        && line.currency == "KRW"
                })
            })
    }
}

pub fn compare(
    payments: Manifest<'_, Payment>,
    ledger: Manifest<'_, Entry>,
) -> Result<Report, Incomplete> {
    let cutoff = payments.boundary.cutoff;
    if ledger.boundary.cutoff != cutoff {
        return Err(Incomplete);
    }
    let payment_items = payments.items()?;
    let ledger_items = ledger.items()?;
    if Controls::payments(payments.boundary, payment_items.clone())? != *payments.controls
        || Controls::ledger(ledger.boundary, ledger_items.clone())? != *ledger.controls
    {
        return Err(Incomplete);
    }
    let mut entries = BTreeMap::new();
    for entry in ledger_items {
        if entry.key.trim().is_empty() || entries.insert(entry.key.as_str(), entry).is_some() {
            return Err(Incomplete);
        }
    }
    let mut report = Report::default();
    let mut seen = BTreeSet::new();
    let mut requests = BTreeSet::new();
    let mut orders = BTreeSet::new();
    for payment in payment_items {
        if payment.id <= 0
            || !seen.insert(payment.id)
            || !requests.insert(payment.request.request_id.as_str())
            || payment.order_id.as_ref().is_some_and(|order| {
                !orders.insert((payment.request.merchant.number(), order.as_str()))
            })
            || payment.requested_at >= cutoff
            || payment.approved_at.is_some_and(|at| {
                at >= cutoff
                    || matches!(
                        payment.status,
                        PaymentStatus::Requested | PaymentStatus::Failed
                    )
            })
            || payment.charge != payment.fee_rate.charge(payment.request.price)
        {
            return Err(Incomplete);
        }
        let key = payment.debit_request_id();
        let entry = entries.remove(key.as_str());
        if payment.status == PaymentStatus::Requested {
            report.pending.insert(key.clone());
        }
        match (payment.status, entry) {
            (PaymentStatus::Failed, Some(_)) => {
                report.findings.insert(key, Finding::Unexpected);
            }
            (_, Some(entry)) if !entry.matches(payment) => {
                report.findings.insert(key, Finding::Mismatch);
            }
            (PaymentStatus::Requested | PaymentStatus::Failed, _) => {}
            (_, None) => {
                report.findings.insert(key, Finding::Missing);
            }
            (_, Some(_)) => report.matched += 1,
        }
    }
    for key in entries.into_keys() {
        report.findings.insert(key.to_owned(), Finding::Unexpected);
    }
    Ok(report)
}

#[cfg(test)]
mod tests;
