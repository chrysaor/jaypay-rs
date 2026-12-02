use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(remittance_service::NAME, remittance_service::app)
}
