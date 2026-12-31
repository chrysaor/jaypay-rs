#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftByTheOldSender {
    PayoutOpen,
    PayoutClosedWithoutTheBank,
    PayoutNotAcknowledged,
    ClaimNotBooked,
    PayoutNotOfOnePayment,
    PayoutWithoutAPublicId,
    PaymentPaidOutNotSettled,
    PaymentNotPaidOut,
    HandoverNotEnded,
    PayoutChangedSinceItWasKept,
}

impl LeftByTheOldSender {
    pub const ALL: [LeftByTheOldSender; 10] = [
        LeftByTheOldSender::PayoutOpen,
        LeftByTheOldSender::PayoutClosedWithoutTheBank,
        LeftByTheOldSender::PayoutNotAcknowledged,
        LeftByTheOldSender::ClaimNotBooked,
        LeftByTheOldSender::PayoutNotOfOnePayment,
        LeftByTheOldSender::PayoutWithoutAPublicId,
        LeftByTheOldSender::PaymentPaidOutNotSettled,
        LeftByTheOldSender::PaymentNotPaidOut,
        LeftByTheOldSender::HandoverNotEnded,
        LeftByTheOldSender::PayoutChangedSinceItWasKept,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::PayoutOpen => "OLD_PAYOUT_OPEN",
            Self::PayoutClosedWithoutTheBank => "OLD_PAYOUT_CLOSED_WITHOUT_THE_BANK",
            Self::PayoutNotAcknowledged => "OLD_PAYOUT_NOT_ACKNOWLEDGED",
            Self::ClaimNotBooked => "OLD_PAYOUT_CLAIM_NOT_BOOKED",
            Self::PayoutNotOfOnePayment => "OLD_PAYOUT_NOT_OF_ONE_PAYMENT",
            Self::PayoutWithoutAPublicId => "OLD_PAYOUT_WITHOUT_A_PUBLIC_ID",
            Self::PaymentPaidOutNotSettled => "PAYMENT_PAID_OUT_NOT_SETTLED",
            Self::PaymentNotPaidOut => "PAYMENT_NOT_PAID_OUT",
            Self::HandoverNotEnded => "OLD_PAYOUT_HANDOVER_NOT_ENDED",
            Self::PayoutChangedSinceItWasKept => "OLD_PAYOUT_CHANGED_SINCE_IT_WAS_KEPT",
        }
    }

    pub fn column(self) -> String {
        self.as_str().to_lowercase()
    }

    pub fn what(self) -> &'static str {
        match self {
            Self::PayoutOpen => {
                "payouts that are UNCONFIRMED, PROCESSING or NEEDS_REVIEW; 0.22.0 follows them until the bank answers, and a person closes the ones it does not answer"
            }
            Self::PayoutClosedWithoutTheBank => {
                "payouts a person closed as not paid that the bank has not answered about since; 0.22.0 asks the bank until it answers"
            }
            Self::PayoutNotAcknowledged => {
                "payouts that are CLOSED_BUT_PAID or PAID_DESPITE_REFUSAL that no person acknowledged; a person acknowledges them in 0.22.0"
            }
            Self::ClaimNotBooked => {
                "second transfers of a payout the ledger has not booked as a claim on the merchant; 0.22.0 books them in its next run"
            }
            Self::PayoutNotOfOnePayment => {
                "payouts that belong to no payment or to more than one; no release ends them, see the limits"
            }
            Self::PayoutWithoutAPublicId => {
                "payouts without a public id; 0.22.0 fills them within seconds of its start"
            }
            Self::PaymentPaidOutNotSettled => {
                "paid payments whose payout moved money and that are not SETTLED; 0.22.0 records them in the ledger and settles them"
            }
            Self::PaymentNotPaidOut => {
                "paid payments the old sender started and did not pay out; 0.22.0 pays them out"
            }
            Self::HandoverNotEnded => {
                "handovers of an old payout that were asked or refused and not taken; the commit that hands over ends them"
            }
            Self::PayoutChangedSinceItWasKept => {
                "payouts an instance of 0.22.0 wrote or changed after this release kept its copy; no instance of 0.22.0 may run beside this release while payouts are not stopped"
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OldSenderLeft(pub Vec<(LeftByTheOldSender, i64)>);

impl OldSenderLeft {
    pub fn nothing(&self) -> bool {
        self.0.is_empty()
    }

    pub fn of(&self, what: LeftByTheOldSender) -> i64 {
        self.0
            .iter()
            .find(|(left, _)| *left == what)
            .map_or(0, |(_, rows)| *rows)
    }

    pub fn named(&self) -> String {
        self.0
            .iter()
            .map(|(left, rows)| format!("{rows} {} ({})", left.as_str(), left.what()))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_left_is_named_with_its_count_and_how_it_ends() {
        let left = OldSenderLeft(vec![
            (LeftByTheOldSender::PayoutOpen, 3),
            (LeftByTheOldSender::PaymentNotPaidOut, 1),
        ]);

        let named = left.named();

        assert!(
            named.starts_with("3 OLD_PAYOUT_OPEN (payouts that are UNCONFIRMED"),
            "{named}"
        );
        assert!(
            named.contains("; 1 PAYMENT_NOT_PAID_OUT (paid payments the old sender started"),
            "{named}"
        );
        assert_eq!(left.of(LeftByTheOldSender::PayoutOpen), 3);
        assert_eq!(left.of(LeftByTheOldSender::ClaimNotBooked), 0);
        assert!(!left.nothing());
        assert!(OldSenderLeft::default().nothing());
    }

    #[test]
    fn every_reason_has_its_own_code_and_column() {
        let mut codes: Vec<&str> = LeftByTheOldSender::ALL
            .into_iter()
            .map(LeftByTheOldSender::as_str)
            .collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), LeftByTheOldSender::ALL.len());
    }
}
