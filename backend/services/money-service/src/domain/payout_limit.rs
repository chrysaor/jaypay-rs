pub const LARGEST_OF_ONE_TRANSFER: i64 = 100_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitsNow {
    pub own: Option<i64>,
    pub largest_by_one_person: i64,
    pub smaller_total: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitAsked {
    pub own: Option<i64>,
    pub seen: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitRefused {
    ChangedMeanwhile,
    NotChanged,
    AboveOnePerson,
    AboveTheTotal,
}

impl LimitRefused {
    pub fn name(self) -> &'static str {
        match self {
            Self::ChangedMeanwhile => "PAYOUT_LIMIT_CHANGED_MEANWHILE",
            Self::NotChanged => "PAYOUT_LIMIT_NOT_CHANGED",
            Self::AboveOnePerson => "PAYOUT_LIMIT_ABOVE_ONE_PERSON",
            Self::AboveTheTotal => "PAYOUT_LIMIT_ABOVE_THE_TOTAL",
        }
    }
}

impl LimitAsked {
    pub fn judged(self, now: LimitsNow) -> Result<(), LimitRefused> {
        if self.seen != now.own {
            return Err(LimitRefused::ChangedMeanwhile);
        }
        match self.own {
            asked if asked == now.own => Err(LimitRefused::NotChanged),
            None => Ok(()),
            Some(maximum) if maximum > now.largest_by_one_person => {
                Err(LimitRefused::AboveOnePerson)
            }
            Some(maximum) if maximum > now.smaller_total => Err(LimitRefused::AboveTheTotal),
            Some(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
