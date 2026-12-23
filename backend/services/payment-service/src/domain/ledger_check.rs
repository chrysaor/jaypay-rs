use super::{PaymentStatus, Price};

pub const CURRENCY: &str = "KRW";
pub const LONGEST_LEDGER_EVIDENCE: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Debit {
    payer: String,
    merchant: String,
    price: Price,
    fee: i64,
    currency: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotDebited {
    pub payer: String,
    pub price: Price,
    pub currency: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disagreement {
    AnotherFlow,
    NoWalletChange,
    WalletChangeNotOfADebit,
    NoCommand,
    CommandOfAnotherResult,
    CommandOfOtherContent,
    NoEntry,
    EntryNotExpected,
    EntryNotOfThePayment,
    NoEvent,
    EventNotOfThePayment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub reason: Disagreement,
    pub shown: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Nothing,
    Debited(Debit),
    Failed(NotDebited),
    Voided(NotDebited),
    Disagrees(Evidence),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentSeen {
    pub id: i64,
    pub status: PaymentStatus,
    pub debit: Debit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    PaymentWithoutADebit,
    DebitOfAFailedPayment,
    DebitDiffers,
    DebitWithoutAPayment,
    LedgerEvidenceBroken,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub finding: Finding,
    pub payment_service: String,
    pub ledger: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Deferred,
    Open,
    Agrees,
    Differs(Found),
}

impl Debit {
    pub fn new(
        payer: String,
        merchant: String,
        price: Price,
        fee: i64,
        currency: String,
    ) -> Option<Self> {
        let names_both = !payer.is_empty() && !merchant.is_empty();
        (names_both && (0..=price.amount()).contains(&fee)).then_some(Self {
            payer,
            merchant,
            price,
            fee,
            currency,
        })
    }

    fn evidence(&self) -> String {
        format!(
            "payer {}, merchant {}, price {}, fee {}, currency {}",
            self.payer,
            self.merchant,
            self.price.amount(),
            self.fee,
            self.currency
        )
    }
}

impl NotDebited {
    fn evidence(&self) -> String {
        format!(
            "payer {}, price {}, currency {}",
            self.payer,
            self.price.amount(),
            self.currency
        )
    }
}

impl Disagreement {
    pub const ALL: [Self; 11] = [
        Self::AnotherFlow,
        Self::NoWalletChange,
        Self::WalletChangeNotOfADebit,
        Self::NoCommand,
        Self::CommandOfAnotherResult,
        Self::CommandOfOtherContent,
        Self::NoEntry,
        Self::EntryNotExpected,
        Self::EntryNotOfThePayment,
        Self::NoEvent,
        Self::EventNotOfThePayment,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::AnotherFlow => "ANOTHER_FLOW",
            Self::NoWalletChange => "NO_WALLET_CHANGE",
            Self::WalletChangeNotOfADebit => "WALLET_CHANGE_NOT_OF_A_DEBIT",
            Self::NoCommand => "NO_COMMAND",
            Self::CommandOfAnotherResult => "COMMAND_OF_ANOTHER_RESULT",
            Self::CommandOfOtherContent => "COMMAND_OF_OTHER_CONTENT",
            Self::NoEntry => "NO_ENTRY",
            Self::EntryNotExpected => "ENTRY_NOT_EXPECTED",
            Self::EntryNotOfThePayment => "ENTRY_NOT_OF_THE_PAYMENT",
            Self::NoEvent => "NO_EVENT",
            Self::EventNotOfThePayment => "EVENT_NOT_OF_THE_PAYMENT",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.name() == name)
    }
}

impl Kept {
    fn evidence(&self) -> String {
        let shown = match self {
            Self::Nothing => "NOTHING".to_owned(),
            Self::Debited(debit) => format!("DEBITED, {}", debit.evidence()),
            Self::Failed(asked) => format!("FAILED, {}", asked.evidence()),
            Self::Voided(asked) => format!("VOIDED, {}", asked.evidence()),
            Self::Disagrees(Evidence { reason, shown }) => {
                format!("DISAGREES, {}, {shown}", reason.name())
            }
        };
        match shown.char_indices().nth(LONGEST_LEDGER_EVIDENCE) {
            Some((end, _)) => shown[..end].to_owned(),
            None => shown,
        }
    }
}

impl PaymentSeen {
    fn evidence(&self) -> String {
        format!("{}, {}", self.status.as_str(), self.debit.evidence())
    }

    fn against(&self, kept: &Kept) -> Result<Verdict, Finding> {
        use PaymentStatus::{Failed, Paid, Requested, Settled};
        match (self.status, kept) {
            (_, Kept::Disagrees(_)) => Err(Finding::LedgerEvidenceBroken),
            (Requested, _) => Ok(Verdict::Open),
            (Paid | Settled, Kept::Debited(debit)) if *debit == self.debit => Ok(Verdict::Agrees),
            (Paid | Settled, Kept::Debited(_)) => Err(Finding::DebitDiffers),
            (Paid | Settled, Kept::Nothing | Kept::Failed(_) | Kept::Voided(_)) => {
                Err(Finding::PaymentWithoutADebit)
            }
            (Failed, Kept::Debited(_)) => Err(Finding::DebitOfAFailedPayment),
            (Failed, Kept::Nothing | Kept::Failed(_) | Kept::Voided(_)) => Ok(Verdict::Agrees),
        }
    }
}

fn without_a_payment(kept: &Kept) -> Result<Verdict, Finding> {
    match kept {
        Kept::Debited(_) | Kept::Disagrees(_) => Err(Finding::DebitWithoutAPayment),
        Kept::Nothing | Kept::Failed(_) | Kept::Voided(_) => Ok(Verdict::Agrees),
    }
}

pub fn judge(before: Option<&PaymentSeen>, kept: &Kept, after: Option<&PaymentSeen>) -> Verdict {
    if before != after {
        return Verdict::Deferred;
    }
    before
        .map_or_else(|| without_a_payment(kept), |payment| payment.against(kept))
        .unwrap_or_else(|finding| {
            Verdict::Differs(Found {
                finding,
                payment_service: before
                    .map_or_else(|| "no payment".to_owned(), PaymentSeen::evidence),
                ledger: kept.evidence(),
            })
        })
}

#[cfg(test)]
mod tests;
