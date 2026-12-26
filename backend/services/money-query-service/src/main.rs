use std::process::ExitCode;

use jaypay_common::server;
use money_query_service::{NAME, adapter::forgetting::JOB};

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => server::run(NAME, money_query_service::app),
        Some(JOB) => server::once(NAME, JOB, money_query_service::forget_handled_recharges),
        Some(other) => {
            eprintln!("{NAME} knows no command {other}; it knows {JOB}");
            ExitCode::FAILURE
        }
    }
}
