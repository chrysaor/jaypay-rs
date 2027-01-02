use std::collections::HashMap;

use crate::{Observation, Series, State, View};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    Complete,
    Incomplete,
}

#[derive(Clone, Copy)]
pub struct Reply<'a> {
    pub source: &'a str,
    pub evaluated_at: u64,
    pub state: State,
    pub coverage: Coverage,
}

pub struct Collector<'a> {
    slots: HashMap<&'a str, usize>,
    interval: u64,
    series: Series,
}

impl<'a> Collector<'a> {
    pub fn new(sources: &[&'a str], interval: u64) -> Option<Self> {
        if sources.is_empty() || interval == 0 || interval.checked_mul(2).is_none() {
            return None;
        }
        let mut slots = HashMap::new();
        for (slot, &source) in sources.iter().enumerate() {
            if source.is_empty() || source.trim() != source || slots.insert(source, slot).is_some()
            {
                return None;
            }
        }
        Some(Self {
            slots,
            interval,
            series: Series::new(sources.len()),
        })
    }

    pub fn collect(&mut self, at: u64, replies: &[Reply<'_>], now: u64) {
        let mut readings = Vec::new();
        let mut gap = false;
        for reply in replies {
            let Some(&slot) = self.slots.get(reply.source) else {
                gap = true;
                continue;
            };
            if reply.evaluated_at != at {
                gap = true;
                continue;
            }
            gap |= reply.coverage == Coverage::Incomplete;
            readings.push((slot, reply.state));
        }
        if gap {
            self.series.observe(
                Observation {
                    at,
                    state: State::Unknown,
                },
                now,
                self.interval,
            );
        }
        self.series.observe_round(at, &readings, now, self.interval);
    }

    pub fn view(&self, now: u64) -> View {
        self.series.view(now, self.interval)
    }
}
