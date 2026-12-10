use std::{fmt, sync::Arc};

use prometheus_client::{
    collector::Collector,
    encoding::{DescriptorEncoder, EncodeMetric},
    metrics::{counter::Counter, gauge::ConstGauge},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::metrics::Metrics;

pub const WORK_AT_ONCE: u32 = 64;

pub(crate) type Place = Arc<OwnedSemaphorePermit>;

tokio::task_local! {
    static PLACE: Place;
}

#[derive(Clone, Debug)]
pub(crate) struct Limit {
    places: Arc<Semaphore>,
    most: u32,
    refused: Counter,
}

#[derive(Debug)]
struct Places(Limit);

impl Collector for Places {
    fn encode(&self, mut encoder: DescriptorEncoder) -> Result<(), fmt::Error> {
        let free = i64::try_from(self.0.places.available_permits()).unwrap_or(i64::MAX);
        let most = i64::from(self.0.most);
        for (name, help, value) in [
            (
                "http_work_at_once",
                "Requests the service works on, with the work that outlived its request",
                most - free,
            ),
            (
                "http_work_at_once_max",
                "Requests the service works on at most, and refuses above",
                most,
            ),
        ] {
            let gauge = ConstGauge::new(value);
            gauge.encode(encoder.encode_descriptor(name, help, None, gauge.metric_type())?)?;
        }
        let refused = &self.0.refused;
        refused.encode(encoder.encode_descriptor(
            "http_work_refused",
            "Requests refused at once because the service worked on as many as it does at most",
            None,
            refused.metric_type(),
        )?)
    }
}

impl Limit {
    pub(crate) fn new(most: u32, metrics: &Metrics) -> Self {
        let limit = Self {
            places: Arc::new(Semaphore::new(most as usize)),
            most,
            refused: Counter::default(),
        };
        metrics.collect(Places(limit.clone()));
        limit
    }

    pub(crate) fn place(&self) -> Option<Place> {
        match self.places.clone().try_acquire_owned() {
            Ok(place) => Some(Arc::new(place)),
            Err(_) => {
                self.refused.inc();
                None
            }
        }
    }
}

pub(crate) fn kept() -> Option<Place> {
    PLACE.try_with(Clone::clone).ok()
}

pub(crate) async fn keeping<F: Future>(place: Option<Place>, work: F) -> F::Output {
    match place {
        Some(place) => PLACE.scope(place, work).await,
        None => work.await,
    }
}
