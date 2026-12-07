use super::{
    Bank, Encryption, FlowSteps, Members, PaymentService, PaymentUseCases, Store, StoreFailed,
    Wallet, WebhookSender,
};
use crate::domain::{
    Listed, NegativeBalance, Page, Payout, PayoutStatus, PayoutStop, Refund, RefundStatus,
    ScheduleChange, StoredMismatch, UnpaidPayment, UnpaidReason,
    export::{Bounded, EXPORT_ROW_LIMIT, ExportRecord, NewExport, Selected, within_the_limit},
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
}

pub trait ExportUseCases: Send + Sync + 'static {
    fn payouts_to_export(
        &self,
        status: PayoutStatus,
    ) -> impl Future<Output = Result<Bounded<Payout>, StoreFailed>> + Send;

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

    fn merchant_payout_stops_to_export(
        &self,
    ) -> impl Future<Output = Result<Bounded<PayoutStop>, StoreFailed>> + Send;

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

fn held<T>(rows: Vec<T>) -> Bounded<T> {
    match within_the_limit(rows) {
        Ok(rows) => Bounded::Rows(rows),
        Err(found) => Bounded::TooMany(found),
    }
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
    ) -> Result<Bounded<Payout>, StoreFailed> {
        let rows = self.store.payouts(status, ONE_MORE_THAN_THE_LIMIT).await?;
        self.counted(rows, Selected::Payouts(status)).await
    }

    async fn unpaid_to_export(
        &self,
        reason: Option<UnpaidReason>,
    ) -> Result<Bounded<UnpaidPayment>, StoreFailed> {
        let mut rows = PaymentUseCases::unpaid(self).await?;
        rows.retain(|unpaid| reason.is_none_or(|reason| unpaid.reason == reason));
        Ok(held(rows))
    }

    async fn mismatches_to_export(&self) -> Result<Bounded<StoredMismatch>, StoreFailed> {
        Ok(held(
            PaymentUseCases::merchant_mismatches(self).await?.mismatches,
        ))
    }

    async fn schedule_changes_to_export(&self) -> Result<Bounded<ScheduleChange>, StoreFailed> {
        let rows = self.store.schedule_changes(ONE_MORE_THAN_THE_LIMIT).await?;
        self.counted(rows, Selected::ScheduleChanges).await
    }

    async fn merchant_payout_stops_to_export(&self) -> Result<Bounded<PayoutStop>, StoreFailed> {
        Ok(held(PaymentUseCases::merchant_payout_stops(self).await?))
    }

    async fn refunds_to_export(
        &self,
        status: RefundStatus,
    ) -> Result<Bounded<Refund>, StoreFailed> {
        let rows = self
            .store
            .refunds_in(status, ONE_MORE_THAN_THE_LIMIT)
            .await?;
        self.counted(rows, Selected::Refunds(status)).await
    }

    async fn negative_balances_to_export(&self) -> Result<Bounded<NegativeBalance>, StoreFailed> {
        Ok(held(PaymentUseCases::negative_balances(self).await?))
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
