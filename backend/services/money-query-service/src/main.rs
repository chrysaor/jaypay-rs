use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(money_query_service::NAME, money_query_service::app)
}
