use std::process::ExitCode;

use axum::Router;
use jaypay_common::server::{self, App};

fn main() -> ExitCode {
    server::run(traffic_generator::NAME, async |metrics| {
        tokio::spawn(traffic_generator::traffic()?.run());
        Ok(App::new(Router::new(), metrics))
    })
}
