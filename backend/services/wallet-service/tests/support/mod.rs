#![allow(dead_code)]

pub mod ledger;
pub mod passes;

use std::time::Duration;

use axum::Router;
use jaypay_common::{database::Database, metrics::Metrics};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::{net::TcpListener, time::sleep};

const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:35e905948140421ac0f2eb620a4c387d3d9de12d20e6654f14917dbd2851e0df";

pub struct Postgres {
    pub container: ContainerAsync<GenericImage>,
    pub port: u16,
}

impl Postgres {
    pub async fn start() -> Self {
        let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
            .with_exposed_port(5432.tcp())
            .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
            .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
            .with_env_var("POSTGRES_USER", "jaypay")
            .with_env_var("POSTGRES_DB", "wallet")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(5432).await.unwrap();
        let postgres = Self { container, port };
        for _ in 0..120 {
            if let Ok(connection) = PgConnection::connect(&postgres.url("wallet")).await {
                connection.close().await.unwrap();
                return postgres;
            }
            sleep(Duration::from_millis(250)).await;
        }
        panic!("PostgreSQL on port {} did not answer", postgres.port);
    }

    pub fn url(&self, database: &str) -> String {
        format!("postgres://jaypay@127.0.0.1:{}/{database}", self.port)
    }

    pub async fn database(&self, metrics: &Metrics) -> Database {
        Database::connect(&self.url("wallet"), None, metrics)
            .await
            .unwrap()
    }
}

pub async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}
