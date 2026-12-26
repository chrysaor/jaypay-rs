use jaypay_top_up_review::Resolution;
use time::OffsetDateTime;

mod verdict;

pub use verdict::{
    Answer, Found, LONGEST_LEDGER_EVIDENCE, LONGEST_WALLET_EVIDENCE, Look, Mark, Records, Seen,
    TopUpResult, Verdict, judge,
};

const CURRENCY: &str = "KRW";
const BANK: &str = "BANK";
const WALLET: &str = "WALLET";
const RECHARGE_SUSPENSE: &str = "RECHARGE_SUSPENSE";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Posting {
    Hold,
    Release,
    Credit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    RefusedCharge,
    RefundUnconfirmed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Voided,
    Credited,
    Held(Hold),
    Released,
    CreditedFromHold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Credit,
    Void,
    Hold(Hold),
    Release(Hold),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    ClaimRefused,
    NothingAsked,
    Voiding,
    RollingBack,
    Crediting,
    HoldingARefusedCharge,
    HoldingARefund,
    HeldForARefund,
    Releasing,
    InReview(Hold),
    Settling(Hold, Resolution),
    Credited,
    CreditedAfterReview,
    Failed,
    RolledBack,
    RefundedAfterReview,
    Refused(Asked),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopUp {
    pub request_id: String,
    pub member: String,
    pub amount: i64,
    pub standing: Standing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub request_id: String,
    pub lines: Vec<Line>,
    pub recorded_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub account: String,
    pub owner: String,
    pub currency: String,
    pub amount: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    Missing,
    Unexpected,
    Mismatch,
    LedgerRecordsDisagree,
    WalletRecordsDisagree,
    NotCompared,
    EntryWithoutATopUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Open,
    Settled,
    Refused,
}

impl Finding {
    pub const ALL: [Self; 7] = [
        Self::Missing,
        Self::Unexpected,
        Self::Mismatch,
        Self::LedgerRecordsDisagree,
        Self::WalletRecordsDisagree,
        Self::NotCompared,
        Self::EntryWithoutATopUp,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "MISSING",
            Self::Unexpected => "UNEXPECTED",
            Self::Mismatch => "MISMATCH",
            Self::LedgerRecordsDisagree => "LEDGER_RECORDS_DISAGREE",
            Self::WalletRecordsDisagree => "WALLET_RECORDS_DISAGREE",
            Self::NotCompared => "NOT_COMPARED",
            Self::EntryWithoutATopUp => "ENTRY_WITHOUT_A_TOP_UP",
        }
    }
}

impl Kept {
    fn postings(self) -> &'static [Posting] {
        use Posting::{Credit, Hold, Release};
        match self {
            Self::Nothing | Self::Voided => &[],
            Self::Credited => &[Credit],
            Self::Held(_) => &[Hold],
            Self::Released => &[Hold, Release],
            Self::CreditedFromHold => &[Hold, Release, Credit],
        }
    }

    fn is_less_than(self, other: Self) -> bool {
        let (mine, theirs) = (self.postings(), other.postings());
        match (self, other) {
            (Self::Nothing, _) => other != Self::Nothing,
            (_, Self::Nothing) => false,
            _ => mine.len() < theirs.len() && mine.iter().all(|posting| theirs.contains(posting)),
        }
    }
}

impl Asked {
    fn leaves(self) -> Kept {
        match self {
            Self::Credit => Kept::Credited,
            Self::Void => Kept::Voided,
            Self::Hold(hold) => Kept::Held(hold),
            Self::Release(_) => Kept::Released,
        }
    }
}

impl Standing {
    fn allowed(self) -> Vec<Kept> {
        use Hold::{RefundUnconfirmed, RefusedCharge};
        use Kept::{Credited, CreditedFromHold, Held, Nothing, Released, Voided};
        match self {
            Self::NothingAsked | Self::ClaimRefused => vec![Nothing],
            Self::Voiding => vec![Nothing, Voided],
            Self::RollingBack | Self::Failed => vec![Voided],
            Self::Crediting => vec![Nothing, Credited],
            Self::HoldingARefusedCharge => vec![Nothing, Held(RefusedCharge)],
            Self::HoldingARefund => vec![Voided, Held(RefundUnconfirmed)],
            Self::HeldForARefund => vec![Held(RefundUnconfirmed)],
            Self::Releasing => vec![Held(RefundUnconfirmed), Released],
            Self::InReview(hold) => vec![Held(hold)],
            Self::Settling(hold, Resolution::Refunded) => vec![Held(hold), Released],
            Self::Settling(hold, Resolution::Charged) => vec![Held(hold), CreditedFromHold],
            Self::Credited => vec![Credited],
            Self::CreditedAfterReview => vec![CreditedFromHold],
            Self::RolledBack => vec![Voided, Released],
            Self::RefundedAfterReview => vec![Released],
            Self::Refused(Asked::Credit | Asked::Void | Asked::Hold(RefusedCharge)) => {
                vec![Nothing]
            }
            Self::Refused(Asked::Hold(RefundUnconfirmed)) => {
                vec![Voided, Held(RefundUnconfirmed)]
            }
            Self::Refused(Asked::Release(hold)) => vec![Held(hold)],
        }
    }

    pub fn moves_no_more(self) -> bool {
        match self {
            Self::NothingAsked
            | Self::Voiding
            | Self::RollingBack
            | Self::Crediting
            | Self::HoldingARefusedCharge
            | Self::HoldingARefund
            | Self::HeldForARefund
            | Self::Releasing
            | Self::InReview(_)
            | Self::Settling(..) => false,
            Self::ClaimRefused
            | Self::Credited
            | Self::CreditedAfterReview
            | Self::Failed
            | Self::RolledBack
            | Self::RefundedAfterReview
            | Self::Refused(_) => true,
        }
    }

    fn progress(self) -> Progress {
        match self {
            Self::NothingAsked
            | Self::Voiding
            | Self::RollingBack
            | Self::Crediting
            | Self::HoldingARefusedCharge
            | Self::HoldingARefund
            | Self::HeldForARefund
            | Self::Releasing
            | Self::Settling(..) => Progress::Open,
            Self::Refused(_) => Progress::Refused,
            Self::InReview(_)
            | Self::Credited
            | Self::CreditedAfterReview
            | Self::ClaimRefused
            | Self::Failed
            | Self::RolledBack
            | Self::RefundedAfterReview => Progress::Settled,
        }
    }

    fn against(self, kept: Kept) -> Result<Progress, Finding> {
        let allowed = self.allowed();
        let held_for_another_reason =
            |allowed: &Kept| matches!((allowed, kept), (Kept::Held(_), Kept::Held(_)));
        if allowed.contains(&kept) {
            Ok(self.progress())
        } else if allowed.iter().any(held_for_another_reason) {
            Err(Finding::Mismatch)
        } else if allowed.iter().any(|allowed| kept.is_less_than(*allowed)) {
            Err(Finding::Missing)
        } else if allowed.iter().any(|allowed| allowed.is_less_than(kept)) {
            Err(Finding::Unexpected)
        } else {
            Err(Finding::Mismatch)
        }
    }
}

impl TopUp {
    fn is_moved_by(&self, posting: Posting, entry: &Entry) -> bool {
        let (bank, wallet, suspense) = (
            (BANK, ""),
            (WALLET, self.member.as_str()),
            (RECHARGE_SUSPENSE, self.request_id.as_str()),
        );
        let (debited, credited) = match posting {
            Posting::Credit => (bank, wallet),
            Posting::Hold => (bank, suspense),
            Posting::Release => (suspense, bank),
        };
        entry.moves(self.amount, debited, credited)
    }
}

impl Entry {
    fn posting(&self) -> Option<Posting> {
        let (id, key) = (self.request_id.as_str(), self.key.as_str());
        if key == id {
            Some(Posting::Credit)
        } else if key.strip_prefix("held:") == Some(id) || key.strip_suffix("-held") == Some(id) {
            Some(Posting::Hold)
        } else if key.strip_prefix("released:") == Some(id)
            || key.strip_suffix("-released") == Some(id)
        {
            Some(Posting::Release)
        } else {
            None
        }
    }

    fn moves(&self, amount: i64, debited: (&str, &str), credited: (&str, &str)) -> bool {
        let is = |line: &Line, (account, owner): (&str, &str), amount: i64| {
            line.account == account
                && line.owner == owner
                && line.currency == CURRENCY
                && line.amount == amount
        };
        let [one, other] = self.lines.as_slice() else {
            return false;
        };
        (is(one, debited, amount) && is(other, credited, -amount))
            || (is(other, debited, amount) && is(one, credited, -amount))
    }
}
