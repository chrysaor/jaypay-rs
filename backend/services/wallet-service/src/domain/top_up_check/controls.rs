use std::collections::BTreeMap;

use jaypay_top_up_review::Resolution;
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::{Boundary, CURRENCY, Entry, Incomplete, RECHARGE_SUSPENSE, Standing, TopUp, WALLET};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Controls {
    pub boundary: Boundary,
    pub credited: i128,
    pub held: i128,
    pub digests: BTreeMap<String, [u8; 32]>,
}

pub trait Item {
    fn key(&self) -> &str;
    fn at(&self) -> OffsetDateTime;
    fn readable(&self) -> bool;
    fn credited(&self) -> i128;
    fn held(&self) -> i128;
    fn digest(&self) -> [u8; 32];
}

impl Controls {
    pub fn of<'a, T: Item + 'a>(
        boundary: Boundary,
        items: impl IntoIterator<Item = &'a T>,
    ) -> Result<Self, Incomplete> {
        let mut controls = Self {
            boundary,
            credited: 0,
            held: 0,
            digests: BTreeMap::new(),
        };
        for item in items {
            let key = item.key();
            if key.trim().is_empty()
                || !item.readable()
                || item.at() >= boundary.cutoff
                || controls
                    .digests
                    .insert(key.to_owned(), item.digest())
                    .is_some()
            {
                return Err(Incomplete);
            }
            controls.credited = controls
                .credited
                .checked_add(item.credited())
                .ok_or(Incomplete)?;
            controls.held = controls.held.checked_add(item.held()).ok_or(Incomplete)?;
        }
        Ok(controls)
    }
}

impl Item for TopUp {
    fn key(&self) -> &str {
        &self.request_id
    }

    fn at(&self) -> OffsetDateTime {
        self.requested_at
    }

    fn readable(&self) -> bool {
        !self.member.trim().is_empty() && self.amount > 0
    }

    fn credited(&self) -> i128 {
        match self.standing {
            Standing::Credited | Standing::CreditedAfterReview => i128::from(self.amount),
            _ => 0,
        }
    }

    fn held(&self) -> i128 {
        match self.standing {
            Standing::Held | Standing::InReview | Standing::Refused { held: true } => {
                i128::from(self.amount)
            }
            _ => 0,
        }
    }

    fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"jaypay.wallet-top-up.v1\0");
        text(&mut hash, &self.request_id);
        text(&mut hash, &self.member);
        hash.update(self.amount.to_be_bytes());
        text(&mut hash, name(self.standing));
        hash.update(self.requested_at.unix_timestamp_nanos().to_be_bytes());
        hash.finalize().into()
    }
}

impl Item for Entry {
    fn key(&self) -> &str {
        &self.key
    }

    fn at(&self) -> OffsetDateTime {
        self.recorded_at
    }

    fn readable(&self) -> bool {
        !self.request_id.trim().is_empty() && !self.lines.is_empty()
    }

    fn credited(&self) -> i128 {
        self.owed_to(WALLET)
    }

    fn held(&self) -> i128 {
        self.owed_to(RECHARGE_SUSPENSE)
    }

    fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(b"jaypay.ledger-top-up.v1\0");
        text(&mut hash, &self.key);
        text(&mut hash, &self.request_id);
        hash.update(self.recorded_at.unix_timestamp_nanos().to_be_bytes());
        let mut lines: Vec<_> = self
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
}

impl Entry {
    fn owed_to(&self, account: &str) -> i128 {
        self.lines
            .iter()
            .filter(|line| line.account == account && line.currency == CURRENCY)
            .map(|line| -i128::from(line.amount))
            .sum()
    }
}

fn text(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

fn name(standing: Standing) -> &'static str {
    match standing {
        Standing::NothingAsked => "NOTHING_ASKED",
        Standing::Crediting => "CREDITING",
        Standing::Holding => "HOLDING",
        Standing::Held => "HELD",
        Standing::Releasing => "RELEASING",
        Standing::InReview => "IN_REVIEW",
        Standing::Settling(Resolution::Charged) => "SETTLING_AS_CHARGED",
        Standing::Settling(Resolution::Refunded) => "SETTLING_AS_REFUNDED",
        Standing::Credited => "CREDITED",
        Standing::CreditedAfterReview => "CREDITED_AFTER_REVIEW",
        Standing::Failed => "FAILED",
        Standing::RolledBack => "ROLLED_BACK",
        Standing::RefundedAfterReview => "REFUNDED_AFTER_REVIEW",
        Standing::Refused { held: true } => "REFUSED_WHILE_HELD",
        Standing::Refused { held: false } => "REFUSED",
    }
}
