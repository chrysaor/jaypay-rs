use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(membership_service::NAME, membership_service::app)
}
