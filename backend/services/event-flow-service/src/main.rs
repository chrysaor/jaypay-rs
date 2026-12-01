use std::process::ExitCode;

use jaypay_common::server;

fn main() -> ExitCode {
    server::run(event_flow_service::NAME, event_flow_service::app)
}
