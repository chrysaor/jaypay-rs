use std::collections::BTreeMap;

use serde::Serialize;
use sqlx::{FromRow, PgConnection, types::Json};
use time::OffsetDateTime;

use super::{
    facts::PostedLine,
    payment_records::{EntryKept, MOST_SHOWN},
    top_up_entries::failed,
};
use crate::{
    application::StoreFailed,
    domain::{AccountType, ClaimStatus, Entry},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PayoutDisagreement {
    NoPayout,
    NoConfirmation,
    NoEntry,
    EntryOfOtherLines,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaidAgain {
    pub request_id: String,
    pub recovered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutKept {
    pub merchant: String,
    pub amount: i64,
    pub offset: i64,
    pub confirmed: bool,
    pub returned: bool,
    pub paid_again: Vec<PaidAgain>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayoutEvidence {
    pub reason: PayoutDisagreement,
    pub entry_key: String,
    pub entry: Option<EntryKept>,
}

pub type PayoutRecords = Result<PayoutKept, PayoutEvidence>;

const PAID_AGAIN: &str = "SELECT payment_id, debit_request_id, status FROM bank_claim \
     WHERE kind = 'PAYOUT_PAID_TWICE' AND payment_id = ANY($1) ORDER BY debit_request_id";

const ENTRIES: &str = "SELECT entry.entry_key, entry.recorded_at, \
     (SELECT count(*) FROM ledger_line line WHERE line.entry_key = entry.entry_key) AS line_count, \
     (SELECT coalesce(jsonb_agg(line), '[]'::jsonb) FROM ( \
         SELECT account_type AS \"accountType\", account_owner AS \"accountOwner\", currency, amount \
         FROM ledger_line WHERE entry_key = entry.entry_key ORDER BY line_id LIMIT $2) line) AS lines \
     FROM ledger_entry entry WHERE entry.entry_key = ANY($1)";

#[derive(FromRow)]
struct ClaimRow {
    payment_id: String,
    debit_request_id: String,
    status: String,
}

#[derive(FromRow)]
struct EntryRow {
    entry_key: String,
    recorded_at: OffsetDateTime,
    line_count: i64,
    lines: Json<Vec<PostedLine>>,
}

const BATCHES: &str = "SELECT payment_id::text, batch_id::text FROM payout_batch_item \
     WHERE payment_id = ANY($1) AND released_at IS NULL";

struct Claimed {
    request_id: String,
    recovered: bool,
}

struct Entries(BTreeMap<String, EntryKept>);

impl Entries {
    fn holds(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    fn against(&self, reason: PayoutDisagreement, key: &str) -> PayoutEvidence {
        PayoutEvidence {
            reason,
            entry_key: key.to_owned(),
            entry: self.0.get(key).cloned(),
        }
    }

    fn is(&self, expected: &Entry) -> Result<bool, PayoutEvidence> {
        match self.0.get(expected.key()) {
            None => Ok(false),
            Some(entry) if entry.is(expected) => Ok(true),
            Some(_) => Err(self.against(PayoutDisagreement::EntryOfOtherLines, expected.key())),
        }
    }

    fn requires(&self, expected: &Entry) -> Result<(), PayoutEvidence> {
        if self.is(expected)? {
            Ok(())
        } else {
            Err(self.against(PayoutDisagreement::NoEntry, expected.key()))
        }
    }

    fn payout(&self, payment_id: &str) -> Result<Option<(Entry, PayoutKept)>, PayoutEvidence> {
        let key = Entry::payout_key(payment_id);
        let Some(kept) = self.0.get(&key) else {
            return Ok(None);
        };
        let of = |kind: AccountType| {
            kept.lines
                .iter()
                .find(|line| line.account_type == kind.name())
        };
        let read = of(AccountType::MerchantPayables).and_then(|payables| {
            let offset = of(AccountType::MerchantReceivables)
                .map_or(Some(0), |line| line.amount.checked_neg())?;
            (payables.amount > 0 && (0..=payables.amount).contains(&offset))
                .then(|| (payables.account_owner.clone(), payables.amount, offset))
        });
        let Some((merchant, amount, offset)) = read else {
            return Err(self.against(PayoutDisagreement::EntryOfOtherLines, &key));
        };
        let expected = Entry::payout(payment_id, &merchant, amount, offset);
        self.is(&expected)?;
        Ok(Some((
            expected,
            PayoutKept {
                merchant,
                amount,
                offset,
                confirmed: false,
                returned: false,
                paid_again: Vec::new(),
            },
        )))
    }

    fn told(
        &self,
        payment_id: &str,
        batch_id: Option<&str>,
        claimed: Vec<Claimed>,
    ) -> Option<PayoutRecords> {
        self.read(payment_id, batch_id, claimed).transpose()
    }

    fn read(
        &self,
        payment_id: &str,
        batch_id: Option<&str>,
        claimed: Vec<Claimed>,
    ) -> Result<Option<PayoutKept>, PayoutEvidence> {
        let (confirmed_key, returned_key) = (
            Entry::confirmed_payout_key(payment_id),
            Entry::returned_payout_key(payment_id),
        );
        let Some((payout, mut kept)) = self.payout(payment_id)? else {
            let orphan = [&confirmed_key, &returned_key]
                .into_iter()
                .find(|key| self.holds(key))
                .cloned()
                .or_else(|| {
                    claimed.first().map(|claim| {
                        Entry::paid_twice(payment_id, &claim.request_id, 0)
                            .key()
                            .to_owned()
                    })
                });
            return orphan.map_or(Ok(None), |key| {
                Err(self.against(PayoutDisagreement::NoPayout, &key))
            });
        };
        let sent = kept.amount - kept.offset;
        let confirmation = batch_id.map_or_else(
            || payout.confirmed_by_the_bank(),
            |batch_id| payout.confirmed_by_its_batch(batch_id),
        );
        match confirmation {
            Some(confirmation) => {
                kept.confirmed = self.is(&confirmation)?;
                kept.returned = self.is(&confirmation.reversed_as(&returned_key))?;
            }
            None if self.holds(&confirmed_key) => {
                return Err(self.against(PayoutDisagreement::EntryOfOtherLines, &confirmed_key));
            }
            None if self.holds(&returned_key) => {
                return Err(self.against(PayoutDisagreement::EntryOfOtherLines, &returned_key));
            }
            None => {}
        }
        if kept.returned && !kept.confirmed {
            return Err(self.against(PayoutDisagreement::NoConfirmation, &returned_key));
        }
        for claim in claimed {
            let again = Entry::paid_twice(payment_id, &claim.request_id, sent);
            self.requires(&again)?;
            if !kept.confirmed {
                return Err(self.against(PayoutDisagreement::NoConfirmation, again.key()));
            }
            let recovery = Entry::recovered(&claim.request_id, sent);
            if claim.recovered {
                self.requires(&recovery)?;
            } else if self.holds(recovery.key()) {
                return Err(self.against(PayoutDisagreement::EntryOfOtherLines, recovery.key()));
            }
            kept.paid_again.push(PaidAgain {
                request_id: claim.request_id,
                recovered: claim.recovered,
            });
        }
        Ok(Some(kept))
    }
}

pub(super) async fn payouts_of(
    snapshot: &mut PgConnection,
    payment_ids: &[&str],
) -> Result<BTreeMap<String, PayoutRecords>, StoreFailed> {
    let claims: Vec<ClaimRow> = sqlx::query_as(PAID_AGAIN)
        .bind(payment_ids)
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?;
    let batches: BTreeMap<String, String> = sqlx::query_as(BATCHES)
        .bind(
            payment_ids
                .iter()
                .filter_map(|payment_id| payment_id.parse().ok())
                .collect::<Vec<i64>>(),
        )
        .fetch_all(&mut *snapshot)
        .await
        .map_err(failed)?
        .into_iter()
        .collect();
    let mut keys: Vec<String> = payment_ids
        .iter()
        .flat_map(|payment_id| {
            [
                Entry::payout_key(payment_id),
                Entry::confirmed_payout_key(payment_id),
                Entry::returned_payout_key(payment_id),
            ]
        })
        .collect();
    keys.extend(claims.iter().flat_map(|claim| {
        [
            Entry::paid_twice(&claim.payment_id, &claim.debit_request_id, 0),
            Entry::recovered(&claim.debit_request_id, 0),
        ]
        .map(|entry| entry.key().to_owned())
    }));
    let rows: Vec<EntryRow> = sqlx::query_as(ENTRIES)
        .bind(&keys)
        .bind(MOST_SHOWN)
        .fetch_all(snapshot)
        .await
        .map_err(failed)?;
    let entries = Entries(
        rows.into_iter()
            .map(|row| {
                (
                    row.entry_key,
                    EntryKept {
                        recorded_at: row.recorded_at,
                        lines: row.lines.0,
                        line_count: row.line_count,
                    },
                )
            })
            .collect(),
    );
    let mut claimed: BTreeMap<String, Vec<Claimed>> = BTreeMap::new();
    for claim in claims {
        claimed.entry(claim.payment_id).or_default().push(Claimed {
            request_id: claim.debit_request_id,
            recovered: claim.status == ClaimStatus::Recovered.name(),
        });
    }
    Ok(payment_ids
        .iter()
        .filter_map(|payment_id| {
            let claimed = claimed.remove(*payment_id).unwrap_or_default();
            entries
                .told(
                    payment_id,
                    batches.get(*payment_id).map(String::as_str),
                    claimed,
                )
                .map(|told| ((*payment_id).to_owned(), told))
        })
        .collect())
}
