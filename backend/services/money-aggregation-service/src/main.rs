use std::process::ExitCode;

use jaypay_common::server::{self, App};

fn main() -> ExitCode {
    server::run(money_aggregation_service::NAME, async |metrics| {
        Ok(App::new(
            money_aggregation_service::routes(metrics.clone())?,
            metrics,
        ))
    })
}
