use jaypay_common::flow::{FlowEvents, Repeat};

use crate::application::{Repeatable, RepeatedRequests};

#[derive(Clone)]
pub struct Flow {
    events: FlowEvents,
}

impl Flow {
    pub fn new(events: FlowEvents) -> Self {
        Self { events }
    }
}

impl RepeatedRequests for Flow {
    fn same_request(&self, request: Repeatable) {
        self.events.repeated(request.name(), Repeat::SameRequest);
    }

    fn other_content(&self, request: Repeatable) {
        self.events.repeated(request.name(), Repeat::OtherContent);
    }
}
