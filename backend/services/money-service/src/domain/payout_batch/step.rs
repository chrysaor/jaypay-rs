use uuid::Uuid;

use crate::domain::{CONFIRMED_PREFIX, Entry, RETURNED_PREFIX};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchStep {
    Moved,
    TakenBack,
}

impl BatchStep {
    pub fn that_posted(entry_key: &str) -> Option<(Self, &str)> {
        [Self::Moved, Self::TakenBack].into_iter().find_map(|step| {
            let payout_key = entry_key.strip_prefix(step.prefix())?;
            Entry::payment_of_the_payout(payout_key)?;
            Some((step, payout_key))
        })
    }

    pub fn prefix(self) -> &'static str {
        match self {
            Self::Moved => CONFIRMED_PREFIX,
            Self::TakenBack => RETURNED_PREFIX,
        }
    }

    pub fn evidence(self) -> &'static str {
        match self {
            Self::Moved => "MOVEMENT",
            Self::TakenBack => "RETURN",
        }
    }

    pub fn direction(self) -> i64 {
        match self {
            Self::Moved => -1,
            Self::TakenBack => 1,
        }
    }

    pub fn allocation_of(self, batch_id: Uuid) -> String {
        match self {
            Self::Moved => batch_id.to_string(),
            Self::TakenBack => format!("{batch_id}:returned"),
        }
    }
}
