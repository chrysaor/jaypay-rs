use std::{
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};

pub use outlast::outbox::Panics;
use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{MetricType, counter::ConstCounter},
};
use tokio::time::sleep;

use crate::metrics::Metrics;

pub const RESTART_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default)]
pub struct Workers(Arc<Mutex<Vec<(&'static str, Panics)>>>);

impl Workers {
    pub fn new(metrics: &Metrics) -> Self {
        metrics.workers()
    }

    pub fn watch(&self, worker: &'static str, panics: Panics) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push((worker, panics));
    }

    pub fn start<W>(
        &self,
        worker: &'static str,
        restart_after: Duration,
        run: impl Fn() -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send + 'static,
    {
        self.start_counted(worker, Panics::default(), restart_after, run);
    }

    pub fn start_counted<W>(
        &self,
        worker: &'static str,
        counted: Panics,
        restart_after: Duration,
        run: impl Fn() -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send + 'static,
    {
        self.watch(worker, counted.clone());
        tokio::spawn(keep_running(worker, counted, restart_after, run));
    }
}

pub async fn keep_running<W>(
    worker: &'static str,
    panics: Panics,
    restart_after: Duration,
    run: impl Fn() -> W,
) where
    W: Future<Output = ()>,
{
    loop {
        let panicked = panics.caught(run()).await.is_err();
        tracing::error!(worker, panicked, "A worker ended and is started again");
        sleep(restart_after).await;
    }
}

impl Collector for Workers {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let watched = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut workers: Vec<(&str, u64)> = Vec::new();
        for (worker, panics) in watched.iter() {
            match workers.iter_mut().find(|(name, _)| name == worker) {
                Some((_, count)) => *count += panics.count(),
                None => workers.push((worker, panics.count())),
            }
        }
        if workers.is_empty() {
            return Ok(());
        }
        let mut family = encoder.encode_descriptor(
            "jaypay_worker_panics",
            "Panics a background worker of this process outlived since the process started",
            None,
            MetricType::Counter,
        )?;
        for (worker, count) in workers {
            ConstCounter::new(count).encode(family.encode_family(&[("worker", worker)])?)?;
        }
        Ok(())
    }
}
