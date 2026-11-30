use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(
        money_aggregation_service::NAME,
        money_aggregation_service::routes,
    )
}
