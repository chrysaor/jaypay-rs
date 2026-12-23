use std::fmt;

pub mod banking;
pub mod comparison;
pub mod entries;
pub mod flow;
pub mod history;
pub mod ledger;
pub mod ledger_findings;
pub mod ledger_pass;
pub mod membership;
pub mod money;
pub mod old_top_ups;
pub mod reviews;
pub mod staff_routes;
pub mod top_up;
pub mod top_up_evidence;
pub mod top_up_reads;
pub mod web;

#[derive(Debug)]
pub struct NotAnswered(String);

impl fmt::Display for NotAnswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotAnswered {}
