use time::OffsetDateTime;
use uuid::Uuid;

use super::{MembershipId, RefundRefusal, Status, money_request_id};

pub const LONGEST_REMITTANCE_EVIDENCE: usize = 2_000;
pub const LONGEST_LEDGER_EVIDENCE: usize = 4_000;
pub const WALKED: &str = "entries walked ";

const CURRENCY: &str = "KRW";
const BANK: &str = "BANK";
const WALLET: &str = "WALLET";
const BANK_TRANSFER_CLEARING: &str = "BANK_TRANSFER_CLEARING";
const PAID_AHEAD_OF_BANK: &str = "PAID_AHEAD_OF_BANK";
const NOBODY: &str = "";
const MEMBER: &str = "MEMBER";
const BANK_ACCOUNT: &str = "BANK_ACCOUNT";
const LINES_OF_AN_ENTRY: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: Uuid,
    pub kind: String,
    pub status: String,
    pub from: i64,
    pub to: Option<i64>,
    pub amount: i64,
    pub closed_without_the_bank: bool,
    pub acknowledged_as_paid_after_the_refund: bool,
    pub refund_refusal: Option<String>,
    pub refunded_by: Option<String>,
    pub paid_after_refund: bool,
    pub bank_claim_answered_at: Option<OffsetDateTime>,
    pub updated_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefundedBy {
    ItsOwnRequest,
    Another(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    pub debit_stands: bool,
    pub refunded_by: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    pub bank_paid: bool,
    pub ledger_told: bool,
    pub acknowledged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToMember {
    Requested,
    Debited,
    Completed,
    Failed,
    Refunding,
    Refunded(RefundedBy),
    RefundClosed(Closed),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refunding {
    Usual,
    AheadOfBank(Told),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BankRefund {
    Usual(RefundedBy),
    AheadOfBank(Told),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToBank {
    Requested,
    Debited,
    Transferring,
    Completed,
    Failed,
    Refunding(Refunding),
    Refunded(BankRefund),
    RefundClosed(Closed),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    ToMember(MembershipId, ToMember),
    ToBank(ToBank),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub id: Uuid,
    pub from: MembershipId,
    pub amount: i64,
    pub standing: Standing,
    pub updated_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Look {
    Read(Seen),
    Unreadable(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Debit,
    Credit,
    Refund,
    RefundByAnother,
    Confirmed,
    NotPaid,
    Recovered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub account: String,
    pub owner: String,
    pub currency: String,
    pub amount: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub role: Role,
    pub key: String,
    pub lines: Vec<Line>,
    pub line_count: i64,
    pub refunds: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimStatus {
    Open,
    Settled,
    Recoverable,
    Recovered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub status: ClaimStatus,
    pub refund_request_id: Option<String>,
    pub amount: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub entries: Vec<Entry>,
    pub claim: Option<Claim>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    Missing,
    Unexpected,
    Mismatch,
    EntryWithoutARemittance,
    NotCompared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Open,
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub finding: Finding,
    pub remittance_service: String,
    pub ledger: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Deferred,
    Agrees(Progress),
    Differs(Found),
}

impl Role {
    pub const ALL: [Self; 7] = [
        Self::Debit,
        Self::Credit,
        Self::Refund,
        Self::RefundByAnother,
        Self::Confirmed,
        Self::NotPaid,
        Self::Recovered,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Debit => "DEBIT",
            Self::Credit => "CREDIT",
            Self::Refund => "REFUND",
            Self::RefundByAnother => "REFUND_BY_ANOTHER",
            Self::Confirmed => "CONFIRMED",
            Self::NotPaid => "NOT_PAID",
            Self::Recovered => "RECOVERED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }
}

impl ClaimStatus {
    pub const ALL: [Self; 4] = [
        Self::Open,
        Self::Settled,
        Self::Recoverable,
        Self::Recovered,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Settled => "SETTLED",
            Self::Recoverable => "RECOVERABLE",
            Self::Recovered => "RECOVERED",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|status| status.name() == name)
    }
}

impl Finding {
    pub const ALL: [Self; 5] = [
        Self::Missing,
        Self::Unexpected,
        Self::Mismatch,
        Self::EntryWithoutARemittance,
        Self::NotCompared,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "MISSING",
            Self::Unexpected => "UNEXPECTED",
            Self::Mismatch => "MISMATCH",
            Self::EntryWithoutARemittance => "ENTRY_WITHOUT_A_REMITTANCE",
            Self::NotCompared => "NOT_COMPARED",
        }
    }
}

impl Told {
    fn rests(self) -> bool {
        self.ledger_told && (!self.bank_paid || self.acknowledged)
    }

    fn contradicts(self, claim: ClaimStatus) -> Option<String> {
        let paid = match claim {
            ClaimStatus::Open => None,
            ClaimStatus::Settled => Some(false),
            ClaimStatus::Recoverable | ClaimStatus::Recovered => Some(true),
        };
        if self.acknowledged && claim != ClaimStatus::Recovered {
            Some(format!(
                "a person acknowledged the payment after the refund and the claim is {}",
                claim.name()
            ))
        } else if self.ledger_told && paid != Some(self.bank_paid) {
            Some(format!(
                "the row says the ledger took the answer of the bank, paid {}, and the claim is {}",
                self.bank_paid,
                claim.name()
            ))
        } else {
            None
        }
    }
}

impl Row {
    pub fn look(self) -> Look {
        match self.read() {
            Ok(seen) => Look::Read(seen),
            Err(why) => Look::Unreadable(format!("remittance {}: {why}", self.id)),
        }
    }

    fn read(&self) -> Result<Seen, String> {
        let member = |number: i64, column: &str| {
            MembershipId::parse(&number.to_string())
                .ok_or_else(|| format!("{column} is {number}, which is no membership id"))
        };
        let status = Status::parse(&self.status)
            .ok_or_else(|| format!("the status {} is not one this version reads", self.status))?;
        let standing = match self.kind.as_str() {
            MEMBER => {
                let to = self
                    .to
                    .ok_or_else(|| "a remittance to a member has no receiver".to_owned())?;
                Standing::ToMember(member(to, "to_membership_id")?, self.to_member(status)?)
            }
            BANK_ACCOUNT => Standing::ToBank(self.to_bank(status)),
            kind => return Err(format!("the type {kind} is not one this version reads")),
        };
        Ok(Seen {
            id: self.id,
            from: member(self.from, "from_membership_id")?,
            amount: self.amount,
            standing,
            updated_at: self.updated_at,
        })
    }

    fn to_member(&self, status: Status) -> Result<ToMember, String> {
        Ok(match status {
            Status::Requested => ToMember::Requested,
            Status::Debited => ToMember::Debited,
            Status::Transferring => {
                return Err(format!(
                    "a remittance to a member is {}, which no step reaches",
                    status.as_str()
                ));
            }
            Status::Completed => ToMember::Completed,
            Status::Failed => ToMember::Failed,
            Status::Refunding => ToMember::Refunding,
            Status::Refunded => ToMember::Refunded(self.refunded_by()),
            Status::RefundClosed => ToMember::RefundClosed(self.closed()),
        })
    }

    fn to_bank(&self, status: Status) -> ToBank {
        let told = Told {
            bank_paid: self.paid_after_refund,
            ledger_told: self.bank_claim_answered_at.is_some(),
            acknowledged: self.acknowledged_as_paid_after_the_refund,
        };
        match status {
            Status::Requested => ToBank::Requested,
            Status::Debited => ToBank::Debited,
            Status::Transferring => ToBank::Transferring,
            Status::Completed => ToBank::Completed,
            Status::Failed => ToBank::Failed,
            Status::Refunding if self.closed_without_the_bank => {
                ToBank::Refunding(Refunding::AheadOfBank(told))
            }
            Status::Refunding => ToBank::Refunding(Refunding::Usual),
            Status::Refunded => ToBank::Refunded(match self.refunded_by() {
                RefundedBy::ItsOwnRequest if self.closed_without_the_bank => {
                    BankRefund::AheadOfBank(told)
                }
                by => BankRefund::Usual(by),
            }),
            Status::RefundClosed => ToBank::RefundClosed(self.closed()),
        }
    }

    fn refunded_by(&self) -> RefundedBy {
        match &self.refunded_by {
            Some(request_id) => RefundedBy::Another(request_id.clone()),
            None => RefundedBy::ItsOwnRequest,
        }
    }

    fn closed(&self) -> Closed {
        let refusal = self
            .refund_refusal
            .as_deref()
            .map(|refusal| RefundRefusal::named(Some(refusal)));
        Closed {
            debit_stands: match refusal {
                Some(RefundRefusal::NoDecrease | RefundRefusal::DecreaseNotApplied) => false,
                Some(
                    RefundRefusal::AlreadyRefunded
                    | RefundRefusal::RefundedInPart
                    | RefundRefusal::NotWaitingForTheBank
                    | RefundRefusal::NotRefundable
                    | RefundRefusal::EntryNotPostable,
                )
                | None => true,
            },
            refunded_by: self.refunded_by.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Must,
    May,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Wanted {
    debit: Want,
    credit: Want,
    refund: Want,
    refund_by_another: Want,
    confirmed: Want,
    not_paid: Want,
    recovered: Want,
    claim: Want,
}

impl Wanted {
    const NOTHING: Self = Self {
        debit: Want::Never,
        credit: Want::Never,
        refund: Want::Never,
        refund_by_another: Want::Never,
        confirmed: Want::Never,
        not_paid: Want::Never,
        recovered: Want::Never,
        claim: Want::Never,
    };

    const DEBITED: Self = Self {
        debit: Want::Must,
        ..Self::NOTHING
    };

    fn refunded(by: &RefundedBy) -> Self {
        match by {
            RefundedBy::ItsOwnRequest => Self {
                refund: Want::Must,
                ..Self::DEBITED
            },
            RefundedBy::Another(_) => Self {
                refund_by_another: Want::Must,
                ..Self::DEBITED
            },
        }
    }

    fn closed(closed: &Closed) -> Self {
        if closed.debit_stands {
            Self::DEBITED
        } else {
            Self::NOTHING
        }
    }

    fn ahead_of_bank(claim: Option<ClaimStatus>) -> Self {
        let refunded = Self {
            refund: Want::Must,
            claim: Want::Must,
            ..Self::DEBITED
        };
        match claim {
            None | Some(ClaimStatus::Open) => refunded,
            Some(ClaimStatus::Settled) => Self {
                not_paid: Want::Must,
                ..refunded
            },
            Some(ClaimStatus::Recoverable) => Self {
                confirmed: Want::Must,
                ..refunded
            },
            Some(ClaimStatus::Recovered) => Self {
                confirmed: Want::Must,
                recovered: Want::Must,
                ..refunded
            },
        }
    }

    fn of(self, role: Role) -> Want {
        match role {
            Role::Debit => self.debit,
            Role::Credit => self.credit,
            Role::Refund => self.refund,
            Role::RefundByAnother => self.refund_by_another,
            Role::Confirmed => self.confirmed,
            Role::NotPaid => self.not_paid,
            Role::Recovered => self.recovered,
        }
    }
}

struct Moves {
    key: String,
    debited: (&'static str, String),
    credited: (&'static str, String),
    refunds: Option<String>,
}

impl Seen {
    pub fn debit_request_id(&self) -> String {
        money_request_id(self.id, "decrease")
    }

    pub fn refunded_by_another(&self) -> Option<&str> {
        let by = match &self.standing {
            Standing::ToMember(_, ToMember::Refunded(by))
            | Standing::ToBank(ToBank::Refunded(BankRefund::Usual(by))) => by,
            Standing::ToMember(_, ToMember::RefundClosed(closed))
            | Standing::ToBank(ToBank::RefundClosed(closed)) => {
                return closed.refunded_by.as_deref();
            }
            Standing::ToMember(
                _,
                ToMember::Requested
                | ToMember::Debited
                | ToMember::Completed
                | ToMember::Failed
                | ToMember::Refunding,
            )
            | Standing::ToBank(
                ToBank::Requested
                | ToBank::Debited
                | ToBank::Transferring
                | ToBank::Completed
                | ToBank::Failed
                | ToBank::Refunding(_)
                | ToBank::Refunded(BankRefund::AheadOfBank(_)),
            ) => return None,
        };
        match by {
            RefundedBy::Another(request_id) => Some(request_id),
            RefundedBy::ItsOwnRequest => None,
        }
    }

    pub fn progress(&self) -> Progress {
        let rests = match &self.standing {
            Standing::ToMember(_, at) => match at {
                ToMember::Requested | ToMember::Debited | ToMember::Refunding => false,
                ToMember::Completed
                | ToMember::Failed
                | ToMember::Refunded(_)
                | ToMember::RefundClosed(_) => true,
            },
            Standing::ToBank(at) => match at {
                ToBank::Requested
                | ToBank::Debited
                | ToBank::Transferring
                | ToBank::Refunding(_) => false,
                ToBank::Completed
                | ToBank::Failed
                | ToBank::Refunded(BankRefund::Usual(_))
                | ToBank::RefundClosed(_) => true,
                ToBank::Refunded(BankRefund::AheadOfBank(told)) => told.rests(),
            },
        };
        if rests {
            Progress::Settled
        } else {
            Progress::Open
        }
    }

    fn told(&self) -> Option<Told> {
        match &self.standing {
            Standing::ToBank(
                ToBank::Refunding(Refunding::AheadOfBank(told))
                | ToBank::Refunded(BankRefund::AheadOfBank(told)),
            ) => Some(*told),
            Standing::ToBank(
                ToBank::Requested
                | ToBank::Debited
                | ToBank::Transferring
                | ToBank::Completed
                | ToBank::Failed
                | ToBank::Refunding(Refunding::Usual)
                | ToBank::Refunded(BankRefund::Usual(_))
                | ToBank::RefundClosed(_),
            )
            | Standing::ToMember(..) => None,
        }
    }

    fn wanted(&self, ledger: &Ledger) -> Wanted {
        use Want::{May, Must};
        let claim = ledger.claim.as_ref().map(|claim| claim.status);
        match &self.standing {
            Standing::ToMember(_, at) => match at {
                ToMember::Requested => Wanted {
                    debit: May,
                    ..Wanted::NOTHING
                },
                ToMember::Debited => Wanted {
                    credit: May,
                    ..Wanted::DEBITED
                },
                ToMember::Completed => Wanted {
                    credit: Must,
                    ..Wanted::DEBITED
                },
                ToMember::Failed => Wanted::NOTHING,
                ToMember::Refunding => Wanted {
                    refund: May,
                    ..Wanted::DEBITED
                },
                ToMember::Refunded(by) => Wanted::refunded(by),
                ToMember::RefundClosed(closed) => Wanted::closed(closed),
            },
            Standing::ToBank(at) => match at {
                ToBank::Requested => Wanted {
                    debit: May,
                    ..Wanted::NOTHING
                },
                ToBank::Debited => Wanted::DEBITED,
                ToBank::Transferring => Wanted {
                    confirmed: May,
                    ..Wanted::DEBITED
                },
                ToBank::Completed => Wanted {
                    confirmed: Must,
                    ..Wanted::DEBITED
                },
                ToBank::Failed => Wanted::NOTHING,
                ToBank::Refunding(Refunding::Usual) => Wanted {
                    refund: May,
                    ..Wanted::DEBITED
                },
                ToBank::Refunding(Refunding::AheadOfBank(_)) => {
                    if ledger
                        .entries
                        .iter()
                        .any(|entry| entry.role == Role::Refund)
                    {
                        Wanted::ahead_of_bank(claim)
                    } else {
                        Wanted::DEBITED
                    }
                }
                ToBank::Refunded(BankRefund::Usual(by)) => Wanted::refunded(by),
                ToBank::Refunded(BankRefund::AheadOfBank(_)) => Wanted::ahead_of_bank(claim),
                ToBank::RefundClosed(closed) => Wanted::closed(closed),
            },
        }
    }

    fn moves(&self, role: Role) -> Moves {
        let debit = self.debit_request_id();
        let own = |move_name: &str| money_request_id(self.id, move_name);
        let bank = || (BANK, NOBODY.to_owned());
        let sender = || (WALLET, self.from.as_str().to_owned());
        let item = || (BANK_TRANSFER_CLEARING, debit.clone());
        let claimed = || (PAID_AHEAD_OF_BANK, debit.clone());
        let (waits, receiver) = match &self.standing {
            Standing::ToMember(receiver, _) => (bank(), (WALLET, receiver.as_str().to_owned())),
            Standing::ToBank(_) => (item(), (WALLET, NOBODY.to_owned())),
        };
        let another = self.refunded_by_another().unwrap_or_default().to_owned();
        let (key, debited, credited) = match role {
            Role::Debit => (debit.clone(), sender(), waits),
            Role::Credit => (own("increase"), bank(), receiver),
            Role::Refund if self.told().is_some() => (own("refund"), claimed(), sender()),
            Role::Refund => (own("refund"), waits, sender()),
            Role::RefundByAnother => (another, waits, sender()),
            Role::Confirmed => (format!("confirmed:{debit}"), item(), bank()),
            Role::NotPaid => (format!("not-paid:{debit}"), item(), claimed()),
            Role::Recovered => (format!("recovered:{debit}"), bank(), claimed()),
        };
        Moves {
            key,
            debited,
            credited,
            refunds: (role == Role::RefundByAnother).then_some(debit),
        }
    }

    fn differences(&self, ledger: &Ledger) -> Vec<(Finding, String)> {
        let wanted = self.wanted(ledger);
        let mut differences = Vec::new();
        for role in Role::ALL {
            let name = role.name();
            let posted: Vec<&Entry> = ledger
                .entries
                .iter()
                .filter(|entry| entry.role == role)
                .collect();
            match (wanted.of(role), posted.as_slice()) {
                (Want::Must, []) => {
                    differences.push((Finding::Missing, format!("{name} is missing")))
                }
                (Want::May | Want::Never, []) => {}
                (Want::Never, _) => {
                    differences.push((Finding::Unexpected, format!("{name} is not expected")));
                }
                (Want::Must | Want::May, [entry]) => {
                    if !entry.is(&self.moves(role), self.amount) {
                        differences.push((Finding::Mismatch, format!("{name} has other lines")));
                    }
                }
                (Want::Must | Want::May, _) => {
                    differences.push((Finding::Mismatch, format!("{name} is there twice")));
                }
            }
        }
        match (wanted.claim, &ledger.claim) {
            (Want::Must, None) => {
                differences.push((Finding::Missing, "the claim is missing".to_owned()));
            }
            (Want::Never, Some(_)) => {
                differences.push((Finding::Unexpected, "the claim is not expected".to_owned()));
            }
            (Want::Must | Want::May, Some(claim)) => {
                let refund = money_request_id(self.id, "refund");
                if claim.amount != self.amount
                    || claim.refund_request_id.as_deref() != Some(refund.as_str())
                {
                    differences.push((
                        Finding::Mismatch,
                        "the claim is of another refund or amount".to_owned(),
                    ));
                }
                if let Some(why) = self.told().and_then(|told| told.contradicts(claim.status)) {
                    differences.push((Finding::Mismatch, why));
                }
            }
            (Want::May | Want::Never, None) => {}
        }
        differences
    }

    fn evidence(&self) -> String {
        format!(
            "{:?}, from {}, amount {}",
            self.standing,
            self.from.as_str(),
            self.amount
        )
    }
}

impl Entry {
    fn is(&self, moves: &Moves, amount: i64) -> bool {
        let is = |line: &Line, (account, owner): &(&str, String), amount: i64| {
            line.account == *account
                && line.owner == *owner
                && line.currency == CURRENCY
                && line.amount == amount
        };
        let [one, other] = self.lines.as_slice() else {
            return false;
        };
        self.key == moves.key
            && self.refunds == moves.refunds
            && usize::try_from(self.line_count) == Ok(LINES_OF_AN_ENTRY)
            && ((is(one, &moves.debited, amount) && is(other, &moves.credited, -amount))
                || (is(other, &moves.debited, amount) && is(one, &moves.credited, -amount)))
    }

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
        let refunds = match &self.refunds {
            Some(refunded) => format!(", refunds {refunded}"),
            None => String::new(),
        };
        format!(
            "{} {} [{}], {} lines{refunds}",
            self.role.name(),
            self.key,
            lines.join(", "),
            self.line_count
        )
    }
}

impl Ledger {
    fn evidence(&self) -> String {
        let entries = if self.entries.is_empty() {
            "no entries".to_owned()
        } else {
            let entries: Vec<String> = self.entries.iter().map(Entry::evidence).collect();
            format!("entries {}", entries.join("; "))
        };
        let claim = match &self.claim {
            Some(claim) => format!(
                "claim {} of {}, amount {}",
                claim.status.name(),
                claim.refund_request_id.as_deref().unwrap_or("no refund"),
                claim.amount
            ),
            None => "no claim".to_owned(),
        };
        format!("{entries}, {claim}")
    }
}

impl Ledger {
    pub fn keeps_nothing(&self) -> bool {
        self.entries.is_empty() && self.claim.is_none()
    }
}

impl Found {
    pub fn moved_between_the_two_looks() -> Self {
        Self {
            finding: Finding::NotCompared,
            remittance_service: "the remittance moved between the two looks at it".to_owned(),
            ledger: String::new(),
        }
    }

    pub fn not_answered_for(why: &str) -> Self {
        Self {
            finding: Finding::NotCompared,
            remittance_service: String::new(),
            ledger: at_most(LONGEST_LEDGER_EVIDENCE, why.to_owned()),
        }
    }

    pub fn kept_without_a_remittance(ledger: &Ledger) -> Self {
        Self {
            finding: Finding::EntryWithoutARemittance,
            remittance_service: "no remittance has this id".to_owned(),
            ledger: at_most(LONGEST_LEDGER_EVIDENCE, ledger.evidence()),
        }
    }

    pub fn walked_without_a_remittance(keys: &[&str]) -> Self {
        Self {
            finding: Finding::EntryWithoutARemittance,
            remittance_service: "no remittance has this id".to_owned(),
            ledger: at_most(
                LONGEST_LEDGER_EVIDENCE,
                format!("{WALKED}{}", keys.join("; ")),
            ),
        }
    }
}

pub fn tells_only_what_was_walked(ledger: &str) -> bool {
    ledger.starts_with(WALKED)
}

fn at_most(longest: usize, text: String) -> String {
    match text.char_indices().nth(longest) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

pub fn judge(first: &Look, ledger: &Ledger, second: &Look) -> Verdict {
    if first != second {
        return Verdict::Deferred;
    }
    let differs = |finding, remittance_service: String| {
        Verdict::Differs(Found {
            finding,
            remittance_service: at_most(LONGEST_REMITTANCE_EVIDENCE, remittance_service),
            ledger: at_most(LONGEST_LEDGER_EVIDENCE, ledger.evidence()),
        })
    };
    let seen = match first {
        Look::Read(seen) => seen,
        Look::Unreadable(why) => return differs(Finding::NotCompared, why.clone()),
    };
    let differences = seen.differences(ledger);
    match differences.iter().map(|(finding, _)| *finding).min() {
        None => Verdict::Agrees(seen.progress()),
        Some(finding) => {
            let what: Vec<&str> = differences.iter().map(|(_, what)| what.as_str()).collect();
            differs(finding, format!("{}; {}", seen.evidence(), what.join(", ")))
        }
    }
}

#[cfg(test)]
mod tests;
