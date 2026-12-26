use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => server::run(payment_service::NAME, payment_service::app),
        Some("jobs") => server::work(payment_service::NAME, payment_service::jobs),
        Some(other) => {
            eprintln!(
                "{} knows no command {other}; it knows jobs",
                payment_service::NAME
            );
            ExitCode::FAILURE
        }
    }
}
