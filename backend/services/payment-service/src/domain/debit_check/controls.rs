use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

use super::{Boundary, Entry, Incomplete, Payment, PaymentStatus};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Payments,
    Ledger,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Controls {
    source: Source,
    pub boundary: Boundary,
    pub gross: i128,
    pub net: i128,
    pub digests: BTreeMap<String, [u8; 32]>,
}

impl Controls {
    fn empty(source: Source, boundary: Boundary) -> Self {
        Self {
            source,
            boundary,
            gross: 0,
            net: 0,
            digests: BTreeMap::new(),
        }
    }

    pub fn payments<'a>(
        boundary: Boundary,
        items: impl IntoIterator<Item = &'a Payment>,
    ) -> Result<Self, Incomplete> {
        let mut controls = Self::empty(Source::Payments, boundary);
        for payment in items {
            let key = payment.debit_request_id();
            if controls
                .digests
                .insert(key, payment_digest(payment))
                .is_some()
            {
                return Err(Incomplete);
            }
            if matches!(payment.status, PaymentStatus::Paid | PaymentStatus::Settled) {
                let price = i128::from(payment.request.price.amount());
                let payout = i128::from(payment.charge.payout);
                controls.gross = controls.gross.checked_add(price).ok_or(Incomplete)?;
                controls.net = controls.net.checked_add(payout).ok_or(Incomplete)?;
            }
        }
        Ok(controls)
    }

    pub fn ledger<'a>(
        boundary: Boundary,
        items: impl IntoIterator<Item = &'a Entry>,
    ) -> Result<Self, Incomplete> {
        let mut controls = Self::empty(Source::Ledger, boundary);
        for entry in items {
            let key = entry.key.clone();
            if controls.digests.insert(key, entry_digest(entry)).is_some() {
                return Err(Incomplete);
            }
            for line in entry.lines.iter().filter(|line| line.currency == "KRW") {
                let amount = i128::from(line.amount);
                match line.account.as_str() {
                    "WALLET" => {
                        controls.gross = controls.gross.checked_add(amount).ok_or(Incomplete)?
                    }
                    "MERCHANT_PAYABLES" => {
                        controls.net = controls.net.checked_sub(amount).ok_or(Incomplete)?
                    }
                    _ => {}
                }
            }
        }
        Ok(controls)
    }
}

fn text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

fn payment_digest(payment: &Payment) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"jaypay.payment-debit.v1\0");
    hash.update(payment.id.to_be_bytes());
    text(&mut hash, payment.request.request_id.as_str());
    hash.update([u8::from(payment.order_id.is_some())]);
    if let Some(order) = &payment.order_id {
        text(&mut hash, order.as_str());
    }
    text(&mut hash, payment.request.payer.as_str());
    text(&mut hash, payment.request.merchant.as_str());
    hash.update(payment.request.price.amount().to_be_bytes());
    hash.update(payment.fee_rate.basis_points().to_be_bytes());
    hash.update(payment.charge.fee.to_be_bytes());
    hash.update(payment.charge.payout.to_be_bytes());
    text(&mut hash, payment.status.as_str());
    hash.update(payment.requested_at.unix_timestamp_nanos().to_be_bytes());
    hash.update([u8::from(payment.approved_at.is_some())]);
    if let Some(approved) = payment.approved_at {
        hash.update(approved.unix_timestamp_nanos().to_be_bytes());
    }
    hash.finalize().into()
}

fn entry_digest(entry: &Entry) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"jaypay.ledger-debit.v1\0");
    text(&mut hash, &entry.key);
    text(&mut hash, &entry.merchant);
    let mut lines: Vec<_> = entry
        .lines
        .iter()
        .map(|line| (&line.account, &line.owner, &line.currency, line.amount))
        .collect();
    lines.sort_unstable();
    for (account, owner, currency, amount) in lines {
        text(&mut hash, account);
        text(&mut hash, owner);
        text(&mut hash, currency);
        hash.update(amount.to_be_bytes());
    }
    hash.finalize().into()
}
