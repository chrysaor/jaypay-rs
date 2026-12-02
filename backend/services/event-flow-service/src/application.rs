use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::domain::{Flow, FlowRef, FlowStatus, FlowSummary, FlowType, RecordedStep, ReportedStep};

pub const RECENT: i64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFailed {
    Unavailable,
    Invalid,
}

pub trait FlowStore: Send + Sync + 'static {
    fn record(
        &self,
        reported: &ReportedStep,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn steps(
        &self,
        flow: &FlowRef,
    ) -> impl Future<Output = Result<Vec<RecordedStep>, StoreFailed>> + Send;

    fn recent(
        &self,
        flow_type: Option<FlowType>,
        status: Option<FlowStatus>,
        limit: i64,
    ) -> impl Future<Output = Result<Vec<FlowSummary>, StoreFailed>> + Send;

    fn forget_updated_before(
        &self,
        cutoff: DateTime<Utc>,
    ) -> impl Future<Output = Result<u64, StoreFailed>> + Send;
}

pub trait FlowUseCases: Send + Sync + 'static {
    fn record(
        &self,
        reported: &ReportedStep,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    fn recent(
        &self,
        flow_type: Option<FlowType>,
        status: Option<FlowStatus>,
    ) -> impl Future<Output = Result<Vec<FlowSummary>, StoreFailed>> + Send;

    fn flow(
        &self,
        flow: &FlowRef,
    ) -> impl Future<Output = Result<Option<Flow>, StoreFailed>> + Send;

    fn forget_old_flows(&self) -> impl Future<Output = Result<u64, StoreFailed>> + Send;
}

pub struct FlowService<S> {
    store: S,
    retention: Duration,
}

impl<S: FlowStore> FlowService<S> {
    pub fn new(store: S, retention: Duration) -> Self {
        Self { store, retention }
    }
}

impl<S: FlowStore> FlowUseCases for FlowService<S> {
    async fn record(&self, reported: &ReportedStep) -> Result<(), StoreFailed> {
        self.store.record(reported).await
    }

    async fn recent(
        &self,
        flow_type: Option<FlowType>,
        status: Option<FlowStatus>,
    ) -> Result<Vec<FlowSummary>, StoreFailed> {
        self.store.recent(flow_type, status, RECENT).await
    }

    async fn flow(&self, flow: &FlowRef) -> Result<Option<Flow>, StoreFailed> {
        Ok(Flow::of(flow.clone(), self.store.steps(flow).await?))
    }

    async fn forget_old_flows(&self) -> Result<u64, StoreFailed> {
        let cutoff = chrono::Duration::from_std(self.retention)
            .ok()
            .and_then(|retention| Utc::now().checked_sub_signed(retention))
            .unwrap_or(DateTime::<Utc>::MIN_UTC);
        self.store.forget_updated_before(cutoff).await
    }
}
