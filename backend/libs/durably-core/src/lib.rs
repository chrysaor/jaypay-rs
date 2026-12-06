//! Pieces shared by `durably-outbox` and `durably-deadline`: the error type a
//! handler returns, the growing delay between retries, and the polling loop
//! that drives a worker.
//!
//! Most applications do not use this crate directly.

#![warn(missing_docs)]

use std::fmt::Display;
use std::future::Future;
use std::time::Duration;

/// The error a handler or a transport returns when it fails.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// A delay that doubles after each failed attempt, up to a ceiling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backoff {
    /// The delay after the first failed attempt.
    pub first: Duration,
    /// The longest delay, whatever the number of attempts.
    pub max: Duration,
}

impl Backoff {
    /// The delay after failed attempt number `attempt`, counted from 1.
    pub fn delay(&self, attempt: u32) -> Duration {
        let doublings = attempt.saturating_sub(1).min(31);
        self.first
            .checked_mul(1 << doublings)
            .map_or(self.max, |delay| delay.min(self.max))
    }
}

/// Calls `step` until `shutdown` completes.
///
/// `step` processes at most one item and returns `Ok(Some(_))` when it did.
/// After `Ok(None)`, or after an error, which is logged through `tracing`,
/// the loop waits `poll_interval` before it calls `step` again. A step that
/// has started always finishes before the loop returns.
pub async fn run_until<T, E, F, Fut>(
    poll_interval: Duration,
    shutdown: impl Future<Output = ()>,
    mut step: F,
) where
    E: Display,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Option<T>, E>>,
{
    tokio::pin!(shutdown);
    loop {
        let worked = match step().await {
            Ok(outcome) => outcome.is_some(),
            Err(error) => {
                tracing::warn!(%error, "durably worker step failed");
                false
            }
        };
        let pause = if worked {
            Duration::ZERO
        } else {
            poll_interval
        };
        tokio::select! {
            biased;
            () = &mut shutdown => return,
            () = tokio::time::sleep(pause) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_delay_doubles_after_each_attempt_up_to_its_ceiling() {
        let backoff = Backoff {
            first: Duration::from_secs(10),
            max: Duration::from_secs(60),
        };

        let delays: Vec<u64> = (1..=5).map(|a| backoff.delay(a).as_secs()).collect();

        assert_eq!(delays, vec![10, 20, 40, 60, 60]);
        assert_eq!(backoff.delay(u32::MAX), Duration::from_secs(60));
    }

    #[tokio::test(start_paused = true)]
    async fn the_loop_works_without_pause_while_there_is_work_and_stops_on_shutdown() {
        let calls = Arc::new(AtomicUsize::new(0));
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let counted = calls.clone();
        let mut stop = Some(stop);

        run_until(
            Duration::from_secs(3600),
            async {
                let _ = stopped.await;
            },
            move || {
                let n = counted.fetch_add(1, Ordering::SeqCst);
                if n == 2 {
                    let _ = stop.take().map(|s| s.send(()));
                }
                async move { Ok::<_, String>((n < 2).then_some(())) }
            },
        )
        .await;

        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_step_that_has_started_finishes_when_the_shutdown_comes_in_its_middle() {
        let finished = Arc::new(AtomicUsize::new(0));
        let counted = finished.clone();

        run_until(
            Duration::from_secs(3600),
            tokio::time::sleep(Duration::from_secs(1)),
            move || {
                let counted = counted.clone();
                async move {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    counted.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, String>(Some(()))
                }
            },
        )
        .await;

        assert_eq!(finished.load(Ordering::SeqCst), 1);
    }
}
