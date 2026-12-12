use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(wallet_service::NAME, wallet_service::app)
}
