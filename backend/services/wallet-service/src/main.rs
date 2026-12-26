use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => server::run(wallet_service::NAME, wallet_service::app),
        Some("jobs") => server::work(wallet_service::NAME, wallet_service::jobs),
        Some(other) => {
            eprintln!(
                "{} knows no command {other}; it knows jobs",
                wallet_service::NAME
            );
            ExitCode::FAILURE
        }
    }
}
