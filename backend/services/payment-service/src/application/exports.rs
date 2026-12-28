use std::time::Duration;

use super::{
    Bank, Encryption, FlowSteps, Members, PaymentService, Store, StoreFailed, Wallet, WebhookSender,
};
use crate::domain::{
    BySender, Listed, NegativeBalance, Page, Payout, PayoutStatus, PreparedPayout, Refund,
    RefundStatus, ScheduleChange, StoredMismatch, UnpaidPayment, UnpaidReason,
    export::{
        Bounded, EXPORT_ROW_LIMIT, EXPORT_SCAN_BATCH, ExportRecord, NewExport, Selected,
        within_the_limit,
    },
    webhook::{DeliveryStatus, WebhookDelivery},
};

pub trait Exports {
    fn record_export(
        &self,
        export: &NewExport,
    ) -> impl Future<Output = Result<ExportRecord, StoreFailed>> + Send;

    fn exports(
        &self,
        before: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<ExportRecord>, StoreFailed>> + Send;

    fn rows_selected(
        &self,
        selected: Selected,
    ) -> impl Future<Output = Result<i64, StoreFailed>> + Send;

    fn unpaid_after(
        &self,
        after: Option<i64>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<UnpaidPayment>, StoreFailed>> + Send;

    fn mismatches_up_to(
        &self,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<StoredMismatch>, StoreFailed>> + Send;

    fn negative_balances_up_to(
        &self,
        overdue_after: Duration,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<NegativeBalance>, StoreFailed>> + Send;
}

pub trait ExportUseCases: Send + Sync + 'static {
    fn payouts_to_export(
        &self,
        status: PayoutStatus,
    ) -> impl Future<Output = Result<Bounded<BySender<Payout>>, StoreFailed>> + Send;

    fn unpaid_to_export(
        &self,
        reason: Option<UnpaidReason>,
    ) -> impl Future<Output = Result<Bounded<UnpaidPayment>, StoreFailed>> + Send;

    fn mismatches_to_export(
        &self,
    ) -> impl Future<Output = Result<Bounded<StoredMismatch>, StoreFailed>> + Send;

    fn schedule_changes_to_export(
        &self,
    ) -> impl Future<Output = Result<Bounded<ScheduleChange>, StoreFailed>> + Send;

    fn refunds_to_export(
        &self,
        status: RefundStatus,
    ) -> impl Future<Output = Result<Bounded<Refund>, StoreFailed>> + Send;

    fn negative_balances_to_export(
        &self,
    ) -> impl Future<Output = Result<Bounded<NegativeBalance>, StoreFailed>> + Send;

    fn webhook_deliveries_to_export(
        &self,
        status: DeliveryStatus,
    ) -> impl Future<Output = Result<Bounded<WebhookDelivery>, StoreFailed>> + Send;

    fn exports_to_export(
        &self,
    ) -> impl Future<Output = Result<Bounded<ExportRecord>, StoreFailed>> + Send;

    fn exports(
        &self,
        page: Page,
    ) -> impl Future<Output = Result<Listed<ExportRecord>, StoreFailed>> + Send;

    fn record_export(
        &self,
        export: NewExport,
    ) -> impl Future<Output = Result<ExportRecord, StoreFailed>> + Send;
}

const ONE_MORE_THAN_THE_LIMIT: i64 = EXPORT_ROW_LIMIT + 1;

async fn scanned<T, Fetched>(
    batch: i64,
    most: i64,
    key: impl Fn(&T) -> i64,
    keep: impl Fn(&T) -> bool,
    fetch: impl Fn(Option<i64>, i64) -> Fetched,
) -> Result<Bounded<T>, StoreFailed>
where
    Fetched: Future<Output = Result<Vec<T>, StoreFailed>>,
{
    let mut kept = Vec::new();
    let mut selected = 0_i64;
    let mut after = None;
    loop {
        let page = fetch(after, batch).await?;
        let full = i64::try_from(page.len()).is_ok_and(|read| read >= batch);
        after = page.last().map(&key).or(after);
        for row in page {
            if keep(&row) {
                selected += 1;
                if selected <= most {
                    kept.push(row);
                } else {
                    kept = Vec::new();
                }
            }
        }
        if !full {
            break;
        }
    }
    Ok(if selected <= most {
        Bounded::Rows(kept)
    } else {
        Bounded::TooMany(selected)
    })
}

impl<S, M, W, B, F, H, E> PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
{
    async fn counted<T>(
        &self,
        rows: Vec<T>,
        selected: Selected,
    ) -> Result<Bounded<T>, StoreFailed> {
        match within_the_limit(rows) {
            Ok(rows) => Ok(Bounded::Rows(rows)),
            Err(read) => Ok(Bounded::TooMany(
                self.store.rows_selected(selected).await?.max(read),
            )),
        }
    }
}

impl<S, M, W, B, F, H, E> ExportUseCases for PaymentService<S, M, W, B, F, H, E>
where
    S: Store + Send + Sync + 'static,
    M: Members + Send + Sync + 'static,
    W: Wallet + Send + Sync + 'static,
    B: Bank + Send + Sync + 'static,
    F: FlowSteps + Send + Sync + 'static,
    H: WebhookSender + Send + Sync + 'static,
    E: Encryption + Send + Sync + 'static,
{
    async fn payouts_to_export(
        &self,
        status: PayoutStatus,
    ) -> Result<Bounded<BySender<Payout>>, StoreFailed> {
        let prepared = match PreparedPayout::moved_under(status) {
            Some(moved) => {
                self.store
                    .prepared_payouts(moved, None, ONE_MORE_THAN_THE_LIMIT)
                    .await?
            }
            None => Vec::new(),
        };
        let room = ONE_MORE_THAN_THE_LIMIT - i64::try_from(prepared.len()).unwrap_or(i64::MAX);
        let of_the_old_sender = if room > 0 {
            self.store.payouts(status, None, room).await?
        } else {
            Vec::new()
        };
        let rows = prepared
            .into_iter()
            .map(BySender::Prepared)
            .chain(of_the_old_sender.into_iter().map(BySender::Old))
            .collect();
        self.counted(rows, Selected::Payouts(status)).await
    }

    async fn unpaid_to_export(
        &self,
        reason: Option<UnpaidReason>,
    ) -> Result<Bounded<UnpaidPayment>, StoreFailed> {
        scanned(
            EXPORT_SCAN_BATCH,
            EXPORT_ROW_LIMIT,
            |unpaid: &UnpaidPayment| unpaid.payment.id,
            |unpaid| reason.is_none_or(|reason| unpaid.reason == reason),
            |after, limit| self.store.unpaid_after(after, limit),
        )
        .await
    }

    async fn mismatches_to_export(&self) -> Result<Bounded<StoredMismatch>, StoreFailed> {
        let rows = self.store.mismatches_up_to(ONE_MORE_THAN_THE_LIMIT).await?;
        self.counted(rows, Selected::Mismatches).await
    }

    async fn schedule_changes_to_export(&self) -> Result<Bounded<ScheduleChange>, StoreFailed> {
        let rows = self
            .store
            .schedule_changes(None, ONE_MORE_THAN_THE_LIMIT)
            .await?;
        self.counted(rows, Selected::ScheduleChanges).await
    }

    async fn refunds_to_export(
        &self,
        status: RefundStatus,
    ) -> Result<Bounded<Refund>, StoreFailed> {
        let rows = self
            .store
            .refunds_in(status, None, ONE_MORE_THAN_THE_LIMIT)
            .await?;
        self.counted(rows, Selected::Refunds(status)).await
    }

    async fn negative_balances_to_export(&self) -> Result<Bounded<NegativeBalance>, StoreFailed> {
        let rows = self
            .store
            .negative_balances_up_to(self.negative_balance_overdue_after, ONE_MORE_THAN_THE_LIMIT)
            .await?;
        self.counted(rows, Selected::NegativeBalances).await
    }

    async fn webhook_deliveries_to_export(
        &self,
        status: DeliveryStatus,
    ) -> Result<Bounded<WebhookDelivery>, StoreFailed> {
        let rows = self
            .store
            .webhook_deliveries(None, Some(status), None, ONE_MORE_THAN_THE_LIMIT)
            .await?;
        self.counted(rows, Selected::WebhookDeliveries(status))
            .await
    }

    async fn exports_to_export(&self) -> Result<Bounded<ExportRecord>, StoreFailed> {
        let rows = self.store.exports(None, ONE_MORE_THAN_THE_LIMIT).await?;
        self.counted(rows, Selected::Exports).await
    }

    async fn exports(&self, page: Page) -> Result<Listed<ExportRecord>, StoreFailed> {
        let found = self.store.exports(page.before, page.one_more()).await?;
        Ok(page.cut(found, |export| export.id))
    }

    async fn record_export(&self, export: NewExport) -> Result<ExportRecord, StoreFailed> {
        self.store.record_export(&export).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn scanned_of(
        rows: Vec<i64>,
        batch: i64,
        most: i64,
        keep: impl Fn(&i64) -> bool,
    ) -> (Bounded<i64>, Vec<(Option<i64>, i64)>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let found = scanned(
            batch,
            most,
            |row: &i64| *row,
            keep,
            |after, limit| {
                asked.lock().unwrap().push((after, limit));
                let page: Vec<i64> = rows
                    .iter()
                    .copied()
                    .filter(|row| after.is_none_or(|after| *row > after))
                    .take(usize::try_from(limit).unwrap())
                    .collect();
                async move { Ok(page) }
            },
        )
        .await
        .unwrap();
        (found, asked.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_scan_reads_batch_after_batch_and_keeps_every_row_the_filter_selects() {
        let (found, asked) = scanned_of((1..=7).collect(), 3, 10, |row| row % 2 == 1).await;
        assert_eq!(found, Bounded::Rows(vec![1, 3, 5, 7]));
        assert_eq!(asked, [(None, 3), (Some(3), 3), (Some(6), 3)]);
    }

    #[tokio::test]
    async fn a_scan_that_ends_on_a_full_batch_asks_once_more_and_finds_nothing() {
        let (found, asked) = scanned_of((1..=6).collect(), 3, 10, |_| true).await;
        assert_eq!(found, Bounded::Rows((1..=6).collect()));
        assert_eq!(asked.len(), 3);
    }

    #[tokio::test]
    async fn a_scan_above_the_limit_holds_no_row_and_still_counts_every_selected_one() {
        let (found, _) = scanned_of((1..=20).collect(), 3, 4, |row| row % 2 == 0).await;
        assert_eq!(found, Bounded::TooMany(10));
        let (at_the_limit, _) = scanned_of((1..=8).collect(), 3, 4, |row| row % 2 == 0).await;
        assert_eq!(at_the_limit, Bounded::Rows(vec![2, 4, 6, 8]));
    }
}
