use jaypay_common::{
    http_client::{HttpClient, Method, RawReply, Url},
    instant,
};
use reqwest::StatusCode;
use serde::{Deserialize, de::DeserializeOwned};
use time::{Date, OffsetDateTime};
use tracing::warn;

use super::bank_balance::{day_named, day_text};
use crate::domain::statement::intake::{Issue, Listed};

const ISSUES: &str = "/banking/statement-reconciliation/issues";
const IN_FORCE: &str = "/banking/statement-reconciliation/statements/{day}/in-force";
const LINES_IN_FORCE: &str = "/banking/statement-reconciliation/statements/{day}/in-force/lines";
const NOT_FOUND: &str = "STATEMENT_NOT_FOUND";
const REPLACED: &str = "STATEMENT_REPLACED";
pub const LINES_OF_A_PAGE: usize = 200;

#[derive(Debug, PartialEq, Eq)]
pub enum Asked<T> {
    Answered(T),
    NotKept,
    NotAnswered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueList {
    pub account: String,
    pub issues: Vec<Listed>,
    pub disputed: Vec<Date>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InForce {
    pub account: String,
    pub day: Date,
    pub document: String,
    pub sequence: i32,
    pub revision: i32,
    pub opening: i64,
    pub closing: i64,
    pub credits: i128,
    pub debits: i128,
    pub line_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineInForce {
    pub transaction_number: i64,
    pub request_id: String,
    pub amount: i64,
    pub booked_at: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinePage {
    pub lines: Vec<LineInForce>,
    pub next_after: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueAnswer {
    day: String,
    document: String,
    sequence: i32,
    digest: String,
    closing_balance: i64,
    listed_at: String,
}

impl IssueAnswer {
    fn listed(self) -> Option<Listed> {
        Some(Listed {
            issue: Issue {
                day: day_named(&self.day)?,
                revision: self.sequence,
                document: self.document,
                digest: digest_named(&self.digest)?,
                closing: self.closing_balance,
            },
            listed_at: instant::parse(&self.listed_at)?,
        })
    }
}

#[derive(Deserialize)]
struct DisagreementAnswer {
    day: String,
}

#[derive(Deserialize)]
struct IssuesAnswer {
    account: String,
    issues: Vec<IssueAnswer>,
    disagreements: Vec<DisagreementAnswer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InForceAnswer {
    account: String,
    day: String,
    document: String,
    sequence: i32,
    revision: i32,
    opening_balance: i64,
    closing_balance: i64,
    control_credits: String,
    control_debits: String,
    line_count: i64,
}

impl InForceAnswer {
    fn in_force(self) -> Option<InForce> {
        Some(InForce {
            account: self.account,
            day: day_named(&self.day)?,
            document: self.document,
            sequence: self.sequence,
            revision: self.revision,
            opening: self.opening_balance,
            closing: self.closing_balance,
            credits: self.control_credits.parse().ok()?,
            debits: self.control_debits.parse().ok()?,
            line_count: usize::try_from(self.line_count).ok()?,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LineAnswer {
    transaction_number: i64,
    request_id: String,
    amount: i64,
    booked_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinesAnswer {
    lines: Vec<LineAnswer>,
    next_after: Option<String>,
}

impl LinesAnswer {
    fn page(self) -> Option<LinePage> {
        Some(LinePage {
            lines: self
                .lines
                .into_iter()
                .map(|line| {
                    Some(LineInForce {
                        transaction_number: line.transaction_number,
                        request_id: line.request_id,
                        amount: line.amount,
                        booked_at: instant::parse(&line.booked_at)?,
                    })
                })
                .collect::<Option<_>>()?,
            next_after: self.next_after,
        })
    }
}

#[derive(Deserialize)]
struct Rejected {
    error: String,
}

fn digest_named(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let digit = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let mut digest = [0; 32];
    let (pairs, _) = bytes.as_chunks::<2>();
    for (value, [high, low]) in digest.iter_mut().zip(pairs) {
        *value = digit(*high)? << 4 | digit(*low)?;
    }
    Some(digest)
}

#[derive(Clone)]
pub struct StatementReads {
    client: HttpClient,
    base: Url,
}

impl StatementReads {
    pub fn new(client: HttpClient, base: Url) -> Self {
        Self { client, base }
    }

    async fn read<T: DeserializeOwned, R>(
        &self,
        route: &'static str,
        day: Option<Date>,
        query: &[(&str, &str)],
        readable: impl FnOnce(T) -> Option<R>,
    ) -> Asked<R> {
        let day = day.map(day_text);
        let variables: Vec<&str> = day.iter().map(String::as_str).collect();
        let reply: RawReply = match self
            .client
            .exchange(Method::GET, &self.base, route, &variables, |request| {
                request.query(query)
            })
            .await
        {
            Ok(reply) => reply,
            Err(unanswered) => {
                warn!(route, error = %unanswered, "banking-service did not answer about the statements of the bank");
                return Asked::NotAnswered;
            }
        };
        if reply.status.is_success() {
            return match serde_json::from_slice::<T>(&reply.body)
                .ok()
                .and_then(readable)
            {
                Some(read) => Asked::Answered(read),
                None => {
                    warn!(
                        route,
                        "banking-service answered about the statements of the bank with nothing readable"
                    );
                    Asked::NotAnswered
                }
            };
        }
        let error = serde_json::from_slice::<Rejected>(&reply.body)
            .ok()
            .map(|rejected| rejected.error);
        match (reply.status, error.as_deref()) {
            (StatusCode::NOT_FOUND, Some(NOT_FOUND)) | (StatusCode::CONFLICT, Some(REPLACED)) => {
                Asked::NotKept
            }
            (status, error) => {
                warn!(
                    route,
                    status = status.as_u16(),
                    error,
                    "banking-service refused to answer about the statements of the bank"
                );
                Asked::NotAnswered
            }
        }
    }

    pub async fn issues(&self, from: Date, to: Date) -> Option<IssueList> {
        let (from, to) = (day_text(from), day_text(to));
        let asked = self
            .read(
                ISSUES,
                None,
                &[("from", &from), ("to", &to)],
                |answer: IssuesAnswer| {
                    Some(IssueList {
                        disputed: answer
                            .disagreements
                            .iter()
                            .map(|disagreement| day_named(&disagreement.day))
                            .collect::<Option<_>>()?,
                        account: answer.account,
                        issues: answer
                            .issues
                            .into_iter()
                            .map(IssueAnswer::listed)
                            .collect::<Option<_>>()?,
                    })
                },
            )
            .await;
        match asked {
            Asked::Answered(list) => Some(list),
            Asked::NotKept | Asked::NotAnswered => None,
        }
    }

    pub async fn in_force(&self, day: Date) -> Asked<InForce> {
        self.read(IN_FORCE, Some(day), &[], InForceAnswer::in_force)
            .await
    }

    pub async fn lines_in_force(
        &self,
        day: Date,
        revision: i32,
        after: Option<&str>,
    ) -> Asked<LinePage> {
        let (revision, size) = (revision.to_string(), LINES_OF_A_PAGE.to_string());
        let mut query = vec![("revision", revision.as_str()), ("size", size.as_str())];
        query.extend(after.map(|after| ("after", after)));
        self.read(LINES_IN_FORCE, Some(day), &query, LinesAnswer::page)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_digest_is_sixty_four_lowercase_hexadecimal_digits() {
        let text = "00ff".repeat(16);
        let digest = digest_named(&text).unwrap();
        assert_eq!(&digest[..4], &[0, 255, 0, 255]);
        assert_eq!(digest_named(&text.to_uppercase()), None);
        assert_eq!(digest_named(&text[2..]), None);
        assert_eq!(digest_named(&format!("{text}00")), None);
        assert_eq!(digest_named(&text.replace('f', "g")), None);
    }
}
