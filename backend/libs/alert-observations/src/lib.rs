#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Clear,
    Pending,
    Firing,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Observation {
    at: u64,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub opened_at: Option<u64>,
    pub pending: bool,
    pub unknown: bool,
    pub last_success: Option<u64>,
}

#[derive(Clone, Copy, Default)]
struct Evidence {
    opened_at: Option<u64>,
    pending: bool,
    last_success: Option<u64>,
}

pub struct Series {
    expected_replicas: usize,
    prior: Evidence,
    latest: Option<Observation>,
    invalid_clock: bool,
}

fn fresh(at: u64, now: u64, interval: u64) -> bool {
    interval > 0
        && now
            .checked_sub(at)
            .zip(interval.checked_mul(2))
            .is_some_and(|(age, limit)| age <= limit)
}

impl Series {
    pub fn new(expected_replicas: usize) -> Self {
        Self {
            expected_replicas,
            prior: Evidence::default(),
            latest: None,
            invalid_clock: false,
        }
    }

    /// Slots are stable indices in the authenticated source inventory, never arrival order.
    pub fn observe_round(&mut self, at: u64, replicas: &[(usize, State)], now: u64, interval: u64) {
        let mut seen = std::collections::HashSet::new();
        let complete = !replicas.is_empty()
            && replicas.len() == self.expected_replicas
            && replicas
                .iter()
                .all(|&(slot, _)| slot < self.expected_replicas && seen.insert(slot));
        if !complete {
            self.observe(
                Observation {
                    at,
                    state: State::Unknown,
                },
                now,
                interval,
            );
        }
        for &(slot, state) in replicas {
            if slot >= self.expected_replicas {
                continue;
            }
            self.observe(Observation { at, state }, now, interval);
        }
    }

    fn observe(&mut self, observation: Observation, now: u64, interval: u64) {
        if let Some(latest) = self.latest {
            if observation.at < latest.at {
                return;
            }
            if observation.at == latest.at {
                if observation.state != latest.state {
                    if latest.state == State::Firing || observation.state == State::Firing {
                        self.prior.opened_at.get_or_insert(latest.at);
                    }
                    self.latest = Some(Observation {
                        state: State::Unknown,
                        ..latest
                    });
                }
                return;
            }
        }
        if !fresh(observation.at, now, interval) {
            self.invalid_clock = true;
            return;
        }
        self.prior = self.evidence();
        self.latest = Some(observation);
        self.invalid_clock = false;
    }

    fn evidence(&self) -> Evidence {
        let Some(latest) = self.latest else {
            return self.prior;
        };
        let opened_at = match latest.state {
            State::Unknown => return self.prior,
            State::Clear => None,
            State::Pending => self.prior.opened_at,
            State::Firing => self.prior.opened_at.or(Some(latest.at)),
        };
        Evidence {
            opened_at,
            pending: latest.state == State::Pending,
            last_success: Some(latest.at),
        }
    }

    pub fn view(&self, now: u64, interval: u64) -> View {
        let evidence = self.evidence();
        View {
            opened_at: evidence.opened_at,
            pending: evidence.pending,
            unknown: self.invalid_clock
                || self.latest.is_none_or(|reading| {
                    reading.state == State::Unknown || !fresh(reading.at, now, interval)
                }),
            last_success: evidence.last_success,
        }
    }
}
