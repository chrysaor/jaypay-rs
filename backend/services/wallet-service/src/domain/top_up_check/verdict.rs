use uuid::Uuid;

use super::{Entry, Finding, Hold, Kept, Posting, Progress, Standing, TopUp};

pub const LONGEST_WALLET_EVIDENCE: usize = 2_000;
pub const LONGEST_LEDGER_EVIDENCE: usize = 4_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopUpResult {
    Pending,
    Failed,
    Succeeded,
    ChargeRefusedButMoved,
    RollbackUnconfirmed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub member: String,
    pub amount: i64,
    pub result: TopUpResult,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Records {
    Nothing,
    Agrees(Answer),
    Disagrees {
        entries: Vec<Entry>,
        opened_elsewhere: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub version: i64,
    pub lease: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub top_up: TopUp,
    pub mark: Mark,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Look {
    Read(Seen),
    Unreadable(String),
}

impl Look {
    pub fn moves_no_more(&self) -> bool {
        matches!(self, Self::Read(seen) if seen.top_up.standing.moves_no_more())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub finding: Finding,
    pub wallet_service: String,
    pub ledger: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Deferred,
    Agrees(Progress),
    Differs(Found),
}

impl Found {
    pub fn moved_between_the_two_looks() -> Self {
        Self {
            finding: Finding::NotCompared,
            wallet_service: "moved between the look before the ledger was asked and the look after"
                .to_owned(),
            ledger: "asked between the two looks, so its answer is not judged".to_owned(),
        }
    }

    pub fn not_answered_for(why: &str) -> Self {
        Self {
            finding: Finding::NotCompared,
            wallet_service: "asked about alone".to_owned(),
            ledger: at_most(
                LONGEST_LEDGER_EVIDENCE,
                format!("answers for other top-ups and not for this one: {why}"),
            ),
        }
    }

    pub fn entries_without_a_top_up(entries: &[&Entry]) -> Self {
        let entries: Vec<String> = entries.iter().map(|entry| entry.evidence()).collect();
        Self {
            finding: Finding::EntryWithoutATopUp,
            wallet_service: "no top-up of its own under this id".to_owned(),
            ledger: at_most(LONGEST_LEDGER_EVIDENCE, entries.join("; ")),
        }
    }
}

impl TopUpResult {
    pub const ALL: [Self; 5] = [
        Self::Pending,
        Self::Failed,
        Self::Succeeded,
        Self::ChargeRefusedButMoved,
        Self::RollbackUnconfirmed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Failed => "FAILED",
            Self::Succeeded => "SUCCEEDED",
            Self::ChargeRefusedButMoved => "CHARGE_REFUSED_BUT_MOVED",
            Self::RollbackUnconfirmed => "ROLLBACK_UNCONFIRMED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|result| result.name() == name)
    }
}

impl Answer {
    fn postings(&self) -> Option<Vec<(Posting, &Entry)>> {
        let mut postings = self
            .entries
            .iter()
            .map(|entry| Some((entry.posting()?, entry)))
            .collect::<Option<Vec<_>>>()?;
        postings.sort_unstable_by_key(|(posting, _)| *posting);
        Some(postings)
    }

    fn kept(&self, postings: &[(Posting, &Entry)]) -> Option<Kept> {
        use TopUpResult::{ChargeRefusedButMoved, Failed, RollbackUnconfirmed, Succeeded};
        let named: Vec<Posting> = postings.iter().map(|(posting, _)| *posting).collect();
        match (self.result, named.as_slice()) {
            (TopUpResult::Pending, []) => Some(Kept::Nothing),
            (Failed, []) => Some(Kept::Voided),
            (Succeeded, [Posting::Credit]) => Some(Kept::Credited),
            (ChargeRefusedButMoved, [Posting::Hold]) => Some(Kept::Held(Hold::RefusedCharge)),
            (RollbackUnconfirmed, [Posting::Hold]) => Some(Kept::Held(Hold::RefundUnconfirmed)),
            (Failed, [Posting::Hold, Posting::Release]) => Some(Kept::Released),
            (Succeeded, [Posting::Hold, Posting::Release, Posting::Credit]) => {
                Some(Kept::CreditedFromHold)
            }
            _ => None,
        }
    }
}

impl TopUp {
    fn kept_by(&self, ledger: &Records) -> Result<Kept, Finding> {
        let answer = match ledger {
            Records::Nothing => return Ok(Kept::Nothing),
            Records::Disagrees {
                opened_elsewhere: true,
                entries,
            } if entries.is_empty() && self.standing == Standing::ClaimRefused => {
                return Ok(Kept::Nothing);
            }
            Records::Disagrees { .. } => return Err(Finding::LedgerRecordsDisagree),
            Records::Agrees(answer) => answer,
        };
        if answer.result == TopUpResult::Pending && self.standing == Standing::ClaimRefused {
            return Err(Finding::Unexpected);
        }
        let postings = answer.postings().ok_or(Finding::LedgerRecordsDisagree)?;
        let kept = answer
            .kept(&postings)
            .ok_or(Finding::LedgerRecordsDisagree)?;
        let same = answer.member == self.member
            && answer.amount == self.amount
            && postings
                .iter()
                .all(|(posting, entry)| self.is_moved_by(*posting, entry));
        same.then_some(kept).ok_or(Finding::Mismatch)
    }
}

impl Seen {
    fn evidence(&self, ledger: &Records) -> String {
        let TopUp {
            member,
            amount,
            standing,
            ..
        } = &self.top_up;
        let action = match self.mark.lease {
            Some(_) => "an action",
            None => "no action",
        };
        let stands = format!(
            "{standing:?}, member {member}, amount {amount}, version {}, {action} in progress",
            self.mark.version
        );
        match (standing, self.top_up.kept_by(ledger)) {
            (Standing::Refused(asked), Ok(kept))
                if kept == asked.leaves() && standing.against(kept).is_err() =>
            {
                format!(
                    "{stands}; refused {asked:?}; the ledger keeps what {asked:?} leaves, \
                     so an earlier send of it may have been kept"
                )
            }
            _ => stands,
        }
    }
}

impl Look {
    fn evidence(&self, ledger: &Records) -> String {
        match self {
            Self::Read(seen) => seen.evidence(ledger),
            Self::Unreadable(why) => why.clone(),
        }
    }
}

impl Entry {
    fn evidence(&self) -> String {
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|line| {
                format!(
                    "{} {:?} {} {}",
                    line.account, line.owner, line.amount, line.currency
                )
            })
            .collect();
        format!("{} [{}]", self.key, lines.join(", "))
    }
}

impl Records {
    fn evidence(&self) -> String {
        let posted = |entries: &[Entry]| {
            if entries.is_empty() {
                "no entries".to_owned()
            } else {
                let entries: Vec<String> = entries.iter().map(Entry::evidence).collect();
                format!("entries {}", entries.join("; "))
            }
        };
        match self {
            Self::Nothing => "NOTHING".to_owned(),
            Self::Disagrees { entries, .. } => format!("DISAGREES, {}", posted(entries)),
            Self::Agrees(answer) => format!(
                "AGREES, {}, member {}, amount {}, {}",
                answer.result.name(),
                answer.member,
                answer.amount,
                posted(&answer.entries)
            ),
        }
    }
}

fn at_most(longest: usize, text: String) -> String {
    match text.char_indices().nth(longest) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

pub fn judge(first: &Look, ledger: &Records, second: Option<&Look>) -> Verdict {
    let differs = |finding, wallet_service| {
        Verdict::Differs(Found {
            finding,
            wallet_service: at_most(LONGEST_WALLET_EVIDENCE, wallet_service),
            ledger: at_most(LONGEST_LEDGER_EVIDENCE, ledger.evidence()),
        })
    };
    let evidence = || first.evidence(ledger);
    let Some(second) = second else {
        return differs(
            Finding::WalletRecordsDisagree,
            format!("{}; gone after the ledger was asked", evidence()),
        );
    };
    if first != second {
        return Verdict::Deferred;
    }
    let Look::Read(Seen { top_up, .. }) = first else {
        return differs(Finding::WalletRecordsDisagree, evidence());
    };
    match top_up
        .kept_by(ledger)
        .and_then(|kept| top_up.standing.against(kept))
    {
        Ok(progress) => Verdict::Agrees(progress),
        Err(finding) => differs(finding, evidence()),
    }
}

#[cfg(test)]
mod tests;
