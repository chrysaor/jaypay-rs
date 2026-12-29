use super::BatchWork;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    Draft,
    Work(BatchWork),
}

impl Checked {
    pub fn name(self) -> &'static str {
        match self {
            Self::Draft => "DRAFT",
            Self::Work(work) => work.name(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecheckOutcome {
    Checking,
    Passed,
    StoppedAgain,
    Dropped,
}

impl RecheckOutcome {
    pub fn of(asked_again: bool, stopped: bool, dropped: bool, done: bool) -> Self {
        if asked_again || stopped {
            Self::StoppedAgain
        } else if dropped {
            Self::Dropped
        } else if done {
            Self::Passed
        } else {
            Self::Checking
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Checking => "CHECKING",
            Self::Passed => "PASSED",
            Self::StoppedAgain => "STOPPED_AGAIN",
            Self::Dropped => "DROPPED",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_recheck_can_pass_and_every_one_before_it_stopped_again() {
        for (asked_again, stopped, dropped, done, outcome) in [
            (false, false, false, false, RecheckOutcome::Checking),
            (false, false, false, true, RecheckOutcome::Passed),
            (false, false, true, false, RecheckOutcome::Dropped),
            (false, true, false, false, RecheckOutcome::StoppedAgain),
            (true, false, false, false, RecheckOutcome::StoppedAgain),
            (true, false, false, true, RecheckOutcome::StoppedAgain),
            (true, false, true, false, RecheckOutcome::StoppedAgain),
        ] {
            assert_eq!(
                RecheckOutcome::of(asked_again, stopped, dropped, done),
                outcome
            );
        }
    }
}
