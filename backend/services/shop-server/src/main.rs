use std::process::ExitCode;

use jaypay_common::server::{self, App};

fn main() -> ExitCode {
    server::run(shop_server::NAME, async |metrics| {
        Ok(App::new(shop_server::routes(metrics.clone())?, metrics))
    })
}
