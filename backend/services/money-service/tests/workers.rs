use std::{
    future::pending,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use durably_outbox::Panics;
use jaypay_common::metrics::Metrics;
use money_service::{adapter::metrics::WorkerPanics, keep_running};
use tokio::{sync::Notify, time::timeout};

const PATIENCE: Duration = Duration::from_secs(20);

#[tokio::test]
async fn a_worker_that_panics_or_ends_is_started_again_and_its_panics_are_served_by_worker() {
    let metrics = Metrics::default();
    let panics = WorkerPanics::new(&metrics);
    let before_any_worker = metrics.encode();
    let of_the_probe = Panics::default();
    let of_its_twin = Panics::default();
    panics.watch("probe", of_the_probe.clone());
    panics.watch("probe", of_its_twin.clone());
    panics.watch("bystander", Panics::default());
    let before = metrics.encode();
    let starts = Arc::new(AtomicUsize::new(0));
    let third = Arc::new(Notify::new());
    let (counted, reached) = (starts.clone(), third.clone());

    let running = tokio::spawn(keep_running(
        "probe",
        of_the_probe,
        Duration::from_millis(1),
        move || {
            let start = counted.fetch_add(1, Ordering::SeqCst);
            let reached = reached.clone();
            async move {
                assert!(start != 0, "the worker panicked");
                if start == 2 {
                    reached.notify_one();
                    pending::<()>().await;
                }
            }
        },
    ));
    timeout(PATIENCE, third.notified())
        .await
        .expect("the worker is started a third time");
    let twin: Result<(), _> = of_its_twin
        .caught(async { panic!("the twin panicked") })
        .await;
    let after = metrics.encode();
    running.abort();

    assert!(twin.is_err());
    assert_eq!(starts.load(Ordering::SeqCst), 3);
    assert!(!before_any_worker.contains("jaypay_worker_panics"));
    assert!(before.contains("# TYPE jaypay_worker_panics counter\n"));
    assert!(before.contains("\njaypay_worker_panics_total{worker=\"probe\"} 0\n"));
    assert!(after.contains("\njaypay_worker_panics_total{worker=\"probe\"} 2\n"));
    assert!(after.contains("\njaypay_worker_panics_total{worker=\"bystander\"} 0\n"));
}
