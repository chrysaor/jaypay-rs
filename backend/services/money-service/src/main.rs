use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => server::run(money_service::NAME, money_service::app),
        Some("bootstrap") => {
            server::once(money_service::NAME, "bootstrap", money_service::bootstrap)
        }
        Some("migrate") => server::once(money_service::NAME, "migrate", money_service::migrate),
        Some("jobs") => server::work(money_service::NAME, money_service::jobs),
        Some(other) => {
            eprintln!(
                "{} knows no command {other}; it knows bootstrap, migrate and jobs",
                money_service::NAME
            );
            ExitCode::FAILURE
        }
    }
}
