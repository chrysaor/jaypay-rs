use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(money_service::NAME, money_service::app)
}
