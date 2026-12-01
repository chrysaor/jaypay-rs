use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(banking_service::NAME, banking_service::app)
}
