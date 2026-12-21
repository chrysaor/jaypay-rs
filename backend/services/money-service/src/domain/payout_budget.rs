#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Totals {
    pub count: u64,
    pub amount: i64,
}

impl Totals {
    fn valid(self) -> bool {
        (self.count == 0) == (self.amount == 0) && i128::from(self.amount) >= i128::from(self.count)
    }

    fn includes(self, merchant: Self) -> bool {
        let Some(count) = self.count.checked_sub(merchant.count) else {
            return false;
        };
        let Some(amount) = self.amount.checked_sub(merchant.amount) else {
            return false;
        };
        Self { count, amount }.valid()
    }

    fn add(self, sent: i64, limit: Self) -> Option<Self> {
        let count = self.count.checked_add(1)?;
        let amount = self.amount.checked_add(sent)?;
        (self.valid() && count <= limit.count && amount <= limit.amount)
            .then_some(Self { count, amount })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    pub round: Totals,
    pub unresolved: Totals,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope<'a> {
    pub currency: &'a str,
    pub merchant: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bucket<'a> {
    pub scope: Scope<'a>,
    pub round: u64,
    pub used: Usage,
    pub limits: Option<Usage>,
}

impl Bucket<'_> {
    fn project(self, scope: Scope<'_>, round: u64, sent: i64) -> Option<Usage> {
        if self.scope != scope || self.round != round {
            return None;
        }
        let limits = self.limits?;
        Some(Usage {
            round: self.used.round.add(sent, limits.round)?,
            unresolved: self.used.unresolved.add(sent, limits.unresolved)?,
        })
    }
}

pub fn propose(
    currency: &str,
    merchant: &str,
    round: u64,
    sent: i64,
    global: Bucket<'_>,
    local: Bucket<'_>,
) -> Option<(Usage, Usage)> {
    if currency.trim().is_empty()
        || merchant.trim().is_empty()
        || round == 0
        || sent <= 0
        || !global.used.round.includes(local.used.round)
        || !global.used.unresolved.includes(local.used.unresolved)
    {
        return None;
    }
    let all = Scope {
        currency,
        merchant: None,
    };
    let one = Scope {
        currency,
        merchant: Some(merchant),
    };
    Some((
        global.project(all, round, sent)?,
        local.project(one, round, sent)?,
    ))
}

#[cfg(test)]
mod tests;
