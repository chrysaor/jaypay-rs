use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => server::run(remittance_service::NAME, remittance_service::app),
        Some("jobs") => server::work(remittance_service::NAME, remittance_service::jobs),
        Some(other) => {
            eprintln!(
                "{} knows no command {other}; it knows jobs",
                remittance_service::NAME
            );
            ExitCode::FAILURE
        }
    }
}
