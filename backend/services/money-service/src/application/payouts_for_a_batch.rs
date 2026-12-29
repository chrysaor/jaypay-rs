use std::collections::{HashMap, HashSet};

use tracing::{info, warn};

use super::{
    Books, Members, MoneyService, PayoutFailed, PayoutRequest, RepeatedRequests, Store,
    StoreFailed, Work, posting,
};
use crate::{
    domain::{
        DebitMismatch, Entry, NoRoom, PayoutFact, PayoutGate, PayoutObligation, PayoutRecordedWhen,
        Posting,
    },
    ledger::{Command, Recorded},
};

pub type PayoutAnswer = Result<PayoutFact, PayoutFailed>;

pub struct KeptPayout {
    pub entry: Entry,
    pub command: Option<Recorded>,
    pub obligation: Option<PayoutObligation>,
}

pub struct DebitKept {
    pub debit: Entry,
    pub refunds: Vec<Entry>,
}

pub struct NewPayout<'a> {
    pub posting: Posting<'a>,
    pub command: &'a Command,
    pub obligation: &'a PayoutObligation,
    pub fee: Option<i64>,
}

pub trait PayoutsAtOnce: Send {
    fn lock_the_order_of(
        &mut self,
        merchant_id: &str,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn payouts_kept(
        &mut self,
        payment_ids: &[&str],
    ) -> impl Future<Output = Result<HashMap<String, KeptPayout>, StoreFailed>> + Send;

    fn lock_debits(
        &mut self,
        debit_request_ids: &[&str],
    ) -> impl Future<Output = Result<HashSet<String>, StoreFailed>> + Send;

    fn payments_paid_under(
        &mut self,
        debit_request_ids: &[&str],
    ) -> impl Future<Output = Result<HashMap<String, String>, StoreFailed>> + Send;

    fn debits_kept(
        &mut self,
        debit_request_ids: &[&str],
    ) -> impl Future<Output = Result<HashMap<String, DebitKept>, StoreFailed>> + Send;

    fn record_payouts(
        &mut self,
        payouts: &[NewPayout<'_>],
    ) -> impl Future<Output = Result<Vec<PayoutObligation>, StoreFailed>> + Send;
}

struct Asked<'a> {
    request: &'a PayoutRequest,
    payout: Entry,
    command: Command,
    obligation: PayoutObligation,
}

impl<'a> Asked<'a> {
    fn of(caller: &str, request: &'a PayoutRequest) -> Self {
        Self {
            request,
            payout: request.payout(),
            command: request.command(Some(caller)),
            obligation: PayoutObligation {
                for_batch: true,
                ..request.obligation()
            },
        }
    }

    fn recorded_as(&self, kept: &KeptPayout) -> Option<PayoutObligation> {
        let command_differs = kept
            .command
            .as_ref()
            .is_some_and(|command| self.command.is(command) == Some(false));
        kept.obligation
            .as_ref()
            .filter(|obligation| {
                kept.entry == self.payout
                    && !command_differs
                    && obligation.same_obligation_as(&self.obligation)
            })
            .cloned()
    }

    fn named_payment_of_the_debit(&self) -> Option<&str> {
        Entry::payment_of_the_debit(&self.request.debit_request_id)
            .filter(|payment_id| *payment_id != self.request.payment_id)
    }
}

struct Open<'a> {
    asked: Vec<Asked<'a>>,
    answers: Vec<Option<PayoutAnswer>>,
}

impl<'a> Open<'a> {
    fn of(asked: Vec<Asked<'a>>) -> Self {
        let answers = asked.iter().map(|_| None).collect();
        Self { asked, answers }
    }

    fn left(&self) -> impl Iterator<Item = (usize, &Asked<'a>)> {
        self.asked
            .iter()
            .enumerate()
            .filter(|(at, _)| self.answers[*at].is_none())
    }

    fn payments(&self) -> Vec<&str> {
        self.left()
            .map(|(_, asked)| asked.request.payment_id.as_str())
            .collect()
    }

    fn debits(&self) -> Vec<&str> {
        self.left()
            .map(|(_, asked)| asked.request.debit_request_id.as_str())
            .collect()
    }

    fn refuse(&mut self, at: usize, refused: PayoutFailed) {
        let PayoutRequest {
            payment_id,
            debit_request_id,
            merchant_id,
            ..
        } = self.asked[at].request;
        info!(
            payment_id,
            debit_request_id,
            merchant_id,
            ?refused,
            "The payout of payment {payment_id} for a batch is refused"
        );
        self.answers[at] = Some(Err(refused));
    }

    fn refuse_each(&mut self, judge: impl Fn(&Asked<'a>) -> Result<(), PayoutFailed>) {
        let refused: Vec<_> = self
            .left()
            .filter_map(|(at, asked)| judge(asked).err().map(|refused| (at, refused)))
            .collect();
        for (at, refused) in refused {
            self.refuse(at, refused);
        }
    }

    fn answered(self) -> Result<Vec<PayoutAnswer>, StoreFailed> {
        self.answers
            .into_iter()
            .map(|answer| answer.ok_or(StoreFailed))
            .collect()
    }
}

impl<S, M, F> MoneyService<S, M, F>
where
    S: Store,
    S::Work: Work<Books: PayoutsAtOnce>,
    M: Members,
    F: RepeatedRequests,
{
    pub async fn record_payouts_for_a_batch(
        &self,
        caller: &str,
        merchant_id: &str,
        requests: &[PayoutRequest],
    ) -> Result<Vec<PayoutAnswer>, PayoutFailed> {
        let mut open = Open::of(
            requests
                .iter()
                .map(|request| Asked::of(caller, request))
                .collect(),
        );
        let mut work = self.store.begin().await?;
        let books = work.books();
        self.answer_the_recorded(books, &mut open).await?;
        if open.left().next().is_none() {
            return Ok(open.answered()?);
        }

        let gate = books.payout_gate_until_the_commit(merchant_id).await?;
        if gate == PayoutGate::NotRead {
            warn!(
                merchant_id,
                "The payouts of merchant {merchant_id} for a batch are refused, because the control row of the payouts was not read"
            );
            return Err(PayoutFailed::ControlNotRead);
        }
        books.lock_the_order_of(merchant_id).await?;
        let locked = books.lock_debits(&open.debits()).await?;
        open.refuse_each(|asked| {
            locked
                .contains(&asked.request.debit_request_id)
                .then_some(())
                .ok_or(PayoutFailed::DebitMismatch(DebitMismatch::NotInLedger))
        });
        self.answer_the_recorded(books, &mut open).await?;
        self.refuse_the_debits_of_others(books, &mut open).await?;
        if matches!(gate, PayoutGate::Blocked(_)) {
            open.refuse_each(|_| Err(PayoutFailed::PayoutsBlocked));
        }
        let debits = books.debits_kept(&open.debits()).await?;
        open.refuse_each(|asked| {
            let kept = debits
                .get(&asked.request.debit_request_id)
                .ok_or(PayoutFailed::DebitMismatch(DebitMismatch::NotInLedger))?;
            asked
                .request
                .backed_by(&kept.debit, &kept.refunds, asked.request.fee)
        });
        if open.left().next().is_none() {
            return Ok(open.answered()?);
        }

        let accepted = self.fit(books, merchant_id, &mut open).await?;
        let new = accepted
            .iter()
            .map(|at| {
                let asked = &open.asked[*at];
                Ok(NewPayout {
                    posting: posting(&asked.payout)?,
                    command: &asked.command,
                    obligation: &asked.obligation,
                    fee: asked.request.fee,
                })
            })
            .collect::<Result<Vec<_>, PayoutFailed>>()?;
        let kept = books.record_payouts(&new).await?;
        drop(new);
        work.commit().await?;
        for (at, obligation) in accepted.into_iter().zip(kept) {
            open.answers[at] = Some(Ok(PayoutFact {
                recorded: PayoutRecordedWhen::Now,
                obligation,
                debit_proved: true,
            }));
        }
        Ok(open.answered()?)
    }

    async fn answer_the_recorded<B: PayoutsAtOnce>(
        &self,
        books: &mut B,
        open: &mut Open<'_>,
    ) -> Result<(), StoreFailed> {
        let kept = books.payouts_kept(&open.payments()).await?;
        let recorded: Vec<_> = open
            .left()
            .filter_map(|(at, asked)| {
                let kept = kept.get(&asked.request.payment_id)?;
                Some((at, asked.recorded_as(kept)))
            })
            .collect();
        for (at, obligation) in recorded {
            match obligation {
                Some(obligation) => {
                    self.repeats.same_request(super::Repeatable::Payout);
                    open.answers[at] = Some(Ok(PayoutFact {
                        recorded: PayoutRecordedWhen::Before,
                        obligation,
                        debit_proved: true,
                    }));
                }
                None => self.refuse_as_recorded_otherwise(open, at),
            }
        }
        Ok(())
    }

    async fn refuse_the_debits_of_others<B: PayoutsAtOnce>(
        &self,
        books: &mut B,
        open: &mut Open<'_>,
    ) -> Result<(), StoreFailed> {
        let under = books.payments_paid_under(&open.debits()).await?;
        let named: Vec<&str> = open
            .left()
            .filter_map(|(_, asked)| asked.named_payment_of_the_debit())
            .collect();
        let mut paid: HashSet<String> = books.payouts_kept(&named).await?.into_keys().collect();
        let mut others = Vec::new();
        for (at, asked) in open.left() {
            let of_another = under
                .get(&asked.request.debit_request_id)
                .is_some_and(|payment_id| *payment_id != asked.request.payment_id)
                || asked
                    .named_payment_of_the_debit()
                    .is_some_and(|payment_id| paid.contains(payment_id));
            if of_another {
                others.push(at);
            } else {
                paid.insert(asked.request.payment_id.clone());
            }
        }
        for at in others {
            self.refuse_as_recorded_otherwise(open, at);
        }
        Ok(())
    }

    async fn fit<B: Books>(
        &self,
        books: &mut B,
        merchant_id: &str,
        open: &mut Open<'_>,
    ) -> Result<Vec<usize>, StoreFailed> {
        let with_an_offset = open.left().any(|(_, asked)| asked.request.offset > 0);
        let mut room = books.room_of(merchant_id, with_an_offset).await?;
        let mut accepted = Vec::new();
        let mut refused = Vec::new();
        for (at, asked) in open.left() {
            match room.take(asked.request.amount, asked.request.offset) {
                Ok(()) => accepted.push(at),
                Err(no_room) => refused.push((at, no_room.into())),
            }
        }
        for (at, no_room) in refused {
            open.refuse(at, no_room);
        }
        Ok(accepted)
    }

    fn refuse_as_recorded_otherwise(&self, open: &mut Open<'_>, at: usize) {
        self.repeats.other_content(super::Repeatable::Payout);
        open.refuse(at, PayoutFailed::RecordedOtherwise);
    }
}

impl From<NoRoom> for PayoutFailed {
    fn from(no_room: NoRoom) -> Self {
        match no_room {
            NoRoom::OffsetOverTheReceivable => Self::OffsetOverTheReceivable,
            NoRoom::Held => Self::MoneyHeld,
            NoRoom::Short => Self::PayableShort,
        }
    }
}
