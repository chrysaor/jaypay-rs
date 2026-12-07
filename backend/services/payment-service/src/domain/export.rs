use time::OffsetDateTime;

use super::{PayoutStatus, RefundStatus, webhook::DeliveryStatus};

pub const EXPORT_ROW_LIMIT: i64 = 50_000;
pub const EXPORT_SCAN_BATCH: i64 = 5_000;
pub const CSV: &str = "CSV";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bounded<T> {
    Rows(Vec<T>),
    TooMany(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selected {
    Payouts(PayoutStatus),
    Refunds(RefundStatus),
    ScheduleChanges,
    WebhookDeliveries(DeliveryStatus),
    Exports,
    Mismatches,
    MerchantStops,
    NegativeBalances,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberIds {
    Whole,
    Masked,
}

impl MemberIds {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Whole => "WHOLE",
            Self::Masked => "MASKED",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportOutcome {
    Exported,
    TooManyRows,
}

impl ExportOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exported => "EXPORTED",
            Self::TooManyRows => "TOO_MANY_ROWS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewExport {
    pub staff: String,
    pub role: String,
    pub groups: String,
    pub view: &'static str,
    pub list: &'static str,
    pub filter: String,
    pub format: &'static str,
    pub member_ids: MemberIds,
    pub outcome: ExportOutcome,
    pub rows: i64,
    pub file_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportRecord {
    pub id: i64,
    pub staff: String,
    pub role: String,
    pub groups: String,
    pub view: String,
    pub list: String,
    pub filter: String,
    pub format: String,
    pub member_ids: String,
    pub outcome: String,
    pub rows: i64,
    pub file_name: Option<String>,
    pub exported_at: OffsetDateTime,
}

pub fn within_the_limit<T>(rows: Vec<T>) -> Result<Vec<T>, i64> {
    let found = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    if found <= EXPORT_ROW_LIMIT {
        Ok(rows)
    } else {
        Err(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_holds_the_limit_and_not_one_row_more() {
        let limit = usize::try_from(EXPORT_ROW_LIMIT).unwrap();
        assert_eq!(
            within_the_limit(vec![0; limit]).map(|rows| rows.len()),
            Ok(limit)
        );
        assert_eq!(
            within_the_limit(vec![0; limit + 1]),
            Err(EXPORT_ROW_LIMIT + 1)
        );
        assert_eq!(within_the_limit(Vec::<u8>::new()), Ok(Vec::new()));
    }
}
