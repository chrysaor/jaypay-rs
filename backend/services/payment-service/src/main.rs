use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(payment_service::NAME, payment_service::app)
}
