use jaypay_common::{
    consumer::{Handler, Refused},
    event,
};
use serde::Deserialize;
use tracing::warn;
use uuid::Uuid;

use super::top_up::{Facts, Posted, TopUpFact};

pub const TOPIC: &str = "jaypay.ledger.entries";
pub const KIND: &str = "ledger.entry-posted";
pub const NEWEST_VERSION: u32 = 1;

const BANK: &str = "BANK";
const WALLET: &str = "WALLET";
const RECHARGE_SUSPENSE: &str = "RECHARGE_SUSPENSE";
const HELD_PREFIX: &str = "held:";
const RELEASED_PREFIX: &str = "released:";
const HELD_BEFORE_SUFFIX: &str = "-held";
const RELEASED_BEFORE_SUFFIX: &str = "-released";

pub const NOT_AN_ENTRY: &str = "The record has no event id or no entry that can be read";

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntryPosted {
    pub entry_key: String,
    pub lines: Vec<PostedLine>,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PostedLine {
    pub account_type: String,
    pub account_owner: String,
    pub amount: i64,
}

impl EntryPosted {
    pub fn top_up_fact(&self) -> Option<TopUpFact> {
        let [one, other] = self.lines.as_slice() else {
            return None;
        };
        let (debit, credit) = if one.amount > 0 {
            (one, other)
        } else {
            (other, one)
        };
        if debit.amount <= 0 || debit.amount.checked_neg() != Some(credit.amount) {
            return None;
        }
        let key = self.entry_key.as_str();
        let (request_id, posted, member) =
            match (debit.account_type.as_str(), credit.account_type.as_str()) {
                (BANK, WALLET) if debit.account_owner.is_empty() => {
                    (key, Posted::Credit, Some(credit.account_owner.clone()))
                }
                (BANK, RECHARGE_SUSPENSE)
                    if debit.account_owner.is_empty()
                        && names(key, HELD_PREFIX, HELD_BEFORE_SUFFIX, &credit.account_owner) =>
                {
                    (credit.account_owner.as_str(), Posted::Hold, None)
                }
                (RECHARGE_SUSPENSE, BANK)
                    if credit.account_owner.is_empty()
                        && names(
                            key,
                            RELEASED_PREFIX,
                            RELEASED_BEFORE_SUFFIX,
                            &debit.account_owner,
                        ) =>
                {
                    (debit.account_owner.as_str(), Posted::Release, None)
                }
                _ => return None,
            };
        (!request_id.is_empty()).then(|| TopUpFact {
            request_id: request_id.to_owned(),
            posted,
            member,
            amount: debit.amount,
        })
    }
}

fn names(key: &str, prefix: &str, suffix: &str, request_id: &str) -> bool {
    key.strip_prefix(prefix) == Some(request_id) || key.strip_suffix(suffix) == Some(request_id)
}

pub fn entry_posted(value: Option<&[u8]>) -> Result<(Uuid, EntryPosted), String> {
    let read = event::read(value, KIND, NEWEST_VERSION).and_then(|event| {
        let id = event.id.clone();
        let entry: EntryPosted = event.payload()?;
        Ok((id, entry))
    });
    let (id, entry) = match read {
        Ok(read) => read,
        Err(failure) => {
            warn!(error = %failure, "A record of the entries of the ledger cannot be read");
            return Err(failure);
        }
    };
    match id.as_deref().map(Uuid::parse_str) {
        Some(Ok(id)) => Ok((id, entry)),
        _ => {
            warn!(
                entry_key = entry.entry_key,
                id, "A record of the entries of the ledger has no event id that can be read"
            );
            Err(NOT_AN_ENTRY.to_owned())
        }
    }
}

#[derive(Clone)]
pub struct LedgerEntryRecords {
    facts: Facts,
}

impl LedgerEntryRecords {
    pub fn new(facts: Facts) -> Self {
        Self { facts }
    }
}

impl Handler for LedgerEntryRecords {
    async fn handle(&self, value: Option<&[u8]>) -> Result<(), Refused> {
        let (event_id, entry) = entry_posted(value).map_err(Refused::Never)?;
        match self.facts.take(event_id, entry.top_up_fact()).await {
            Ok(_) => Ok(()),
            Err(failure) => {
                warn!(
                    %event_id,
                    entry_key = entry.entry_key,
                    %failure,
                    "Could not take an entry of the ledger, so it is read again later"
                );
                Err(Refused::Later)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(account_type: &str, account_owner: &str, amount: i64) -> PostedLine {
        PostedLine {
            account_type: account_type.to_owned(),
            account_owner: account_owner.to_owned(),
            amount,
        }
    }

    fn entry(key: &str, lines: Vec<PostedLine>) -> EntryPosted {
        EntryPosted {
            entry_key: key.to_owned(),
            lines,
        }
    }

    fn fact(request_id: &str, posted: Posted, member: Option<&str>) -> Option<TopUpFact> {
        Some(TopUpFact {
            request_id: request_id.to_owned(),
            posted,
            member: member.map(str::to_owned),
            amount: 7000,
        })
    }

    #[test]
    fn a_credit_from_the_bank_to_a_wallet_under_the_request_id_is_the_credit_of_that_top_up() {
        let credit = entry("r-1", vec![line(BANK, "", 7000), line(WALLET, "42", -7000)]);
        let reversed = entry("r-1", vec![line(WALLET, "42", -7000), line(BANK, "", 7000)]);

        assert_eq!(
            credit.top_up_fact(),
            fact("r-1", Posted::Credit, Some("42"))
        );
        assert_eq!(reversed.top_up_fact(), credit.top_up_fact());
    }

    #[test]
    fn a_hold_and_a_release_name_their_top_up_by_the_suspense_account_and_either_form_of_the_key() {
        let held = |key: &str| {
            entry(
                key,
                vec![line(BANK, "", 7000), line(RECHARGE_SUSPENSE, "r-1", -7000)],
            )
            .top_up_fact()
        };
        let released = |key: &str| {
            entry(
                key,
                vec![line(RECHARGE_SUSPENSE, "r-1", 7000), line(BANK, "", -7000)],
            )
            .top_up_fact()
        };

        assert_eq!(held("held:r-1"), fact("r-1", Posted::Hold, None));
        assert_eq!(held("r-1-held"), fact("r-1", Posted::Hold, None));
        assert_eq!(released("released:r-1"), fact("r-1", Posted::Release, None));
        assert_eq!(released("r-1-released"), fact("r-1", Posted::Release, None));
        assert_eq!(held("held:r-2"), None);
        assert_eq!(held("r-1"), None);
        assert_eq!(held("released:r-1"), None);
        assert_eq!(released("held:r-1"), None);
        assert_eq!(released("r-2-released"), None);
    }

    #[test]
    fn an_entry_of_another_shape_is_no_fact_of_a_top_up() {
        for other in [
            entry(
                "r-1",
                vec![
                    line("DIRECT_TOP_UP_CLEARING", "r-1", 7000),
                    line(WALLET, "42", -7000),
                ],
            ),
            entry(
                "r-1",
                vec![line(BANK, "x", 7000), line(WALLET, "42", -7000)],
            ),
            entry("r-1", vec![line(WALLET, "42", 7000), line(BANK, "", -7000)]),
            entry("r-1", vec![line(BANK, "", 7000), line(WALLET, "42", -6000)]),
            entry(
                "r-1",
                vec![
                    line(BANK, "", 7000),
                    line(WALLET, "42", -6000),
                    line("FEE_REVENUE", "", -1000),
                ],
            ),
            entry(
                "r-1",
                vec![line(BANK, "", i64::MIN), line(WALLET, "42", i64::MIN)],
            ),
            entry("", vec![line(BANK, "", 7000), line(WALLET, "42", -7000)]),
            entry(
                "held:",
                vec![line(BANK, "", 7000), line(RECHARGE_SUSPENSE, "", -7000)],
            ),
        ] {
            assert_eq!(other.top_up_fact(), None, "{other:?}");
        }
    }

    #[test]
    fn a_record_without_an_event_id_is_not_taken() {
        let plain =
            serde_json::json!({"entryKey": "r-1", "postedAt": "2026-12-16T00:00:00Z", "lines": []});

        assert_eq!(
            entry_posted(Some(&serde_json::to_vec(&plain).unwrap())),
            Err(NOT_AN_ENTRY.to_owned())
        );
    }
}
