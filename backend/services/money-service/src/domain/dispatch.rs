#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fact {
    Moved,
    Fenced,
    Timeout,
    NotFound,
    Closed,
    Ack,
    Refused,
    Bad,
    Returned,
    Twice,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Conditions {
    pub issued: bool,
    pub ledger_ready: bool,
    pub gate_open: bool,
    pub remaining_limit: bool,
    pub binding_ok: bool,
    pub successor_approved: bool,
    pub positive: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Case,
    ReturnCase,
    ConfirmEvidence,
    InquireOnly,
    Hold,
    NoBank,
    First,
    Next,
}

pub fn decide(facts: &[Fact], conditions: Conditions) -> Action {
    if !conditions.issued && !facts.is_empty() {
        return Action::Case;
    }
    let mut moved = false;
    let mut fenced = false;
    let mut returned = false;
    for fact in facts {
        match fact {
            Fact::Bad | Fact::Twice => return Action::Case,
            Fact::Moved => moved = true,
            Fact::Fenced => fenced = true,
            Fact::Returned => returned = true,
            Fact::Timeout | Fact::NotFound | Fact::Closed | Fact::Ack | Fact::Refused => {}
        }
    }
    if (moved && fenced) || (returned && !moved) {
        return Action::Case;
    }
    if returned {
        return Action::ReturnCase;
    }
    if moved {
        return Action::ConfirmEvidence;
    }
    if conditions.issued && !fenced {
        return Action::InquireOnly;
    }
    if !conditions.binding_ok || !conditions.ledger_ready {
        return Action::Hold;
    }
    if !conditions.positive {
        return if conditions.issued {
            Action::Case
        } else {
            Action::NoBank
        };
    }
    if !conditions.gate_open || !conditions.remaining_limit {
        return Action::Hold;
    }
    if !conditions.issued {
        Action::First
    } else if conditions.successor_approved {
        Action::Next
    } else {
        Action::Hold
    }
}
