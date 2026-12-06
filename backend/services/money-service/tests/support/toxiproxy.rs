use std::time::Duration;

use jaypay_common::http_client::Url;
use reqwest::StatusCode;
use serde_json::{Value, json};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{Host, IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};

use tokio::time::sleep;

use super::free_port;

pub const TOXIPROXY: &str = "ghcr.io/shopify/toxiproxy";
pub const TOXIPROXY_TAG: &str =
    "2.13.0@sha256:5d3dae09bc185dcc5ff6cf43abf6062a4a720aff0c4306a471e773acdcd107aa";
pub const HOST_OF_THE_TESTS: &str = "host.docker.internal";
const API_LISTENS: &str = "Starting Toxiproxy HTTP server";
const ATTEMPT: Duration = Duration::from_secs(2);
const API_PORT: u16 = 8474;
const PROXY_PORT: u16 = 8666;
const PROXY: &str = "upstream";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toxic {
    AnswersAreLost,
    AnswersAreLate,
    ConnectionsAreReset,
}

impl Toxic {
    fn name(self) -> &'static str {
        match self {
            Self::AnswersAreLost => "answers-are-lost",
            Self::AnswersAreLate => "answers-are-late",
            Self::ConnectionsAreReset => "connections-are-reset",
        }
    }

    fn body(self) -> Value {
        let (kind, attributes) = match self {
            Self::AnswersAreLost => ("timeout", json!({ "timeout": 0 })),
            Self::AnswersAreLate => ("latency", json!({ "latency": 3_600_000, "jitter": 0 })),
            Self::ConnectionsAreReset => ("reset_peer", json!({ "timeout": 0 })),
        };
        json!({
            "name": self.name(),
            "type": kind,
            "stream": "downstream",
            "toxicity": 1.0,
            "attributes": attributes,
        })
    }
}

pub struct Toxiproxy {
    _container: ContainerAsync<GenericImage>,
    api: String,
    client: reqwest::Client,
    pub listens: Url,
}

impl Toxiproxy {
    pub async fn before(upstream_port: u16) -> Self {
        let container = GenericImage::new(TOXIPROXY, TOXIPROXY_TAG)
            .with_wait_for(WaitFor::message_on_stdout(API_LISTENS))
            .with_mapped_port(free_port(), API_PORT.tcp())
            .with_mapped_port(free_port(), PROXY_PORT.tcp())
            .with_host(HOST_OF_THE_TESTS, Host::HostGateway)
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .unwrap();
        let api = format!(
            "http://127.0.0.1:{}",
            container.get_host_port_ipv4(API_PORT).await.unwrap()
        );
        let listens = Url::parse(&format!(
            "http://127.0.0.1:{}",
            container.get_host_port_ipv4(PROXY_PORT).await.unwrap()
        ))
        .unwrap();
        let proxy = Self {
            _container: container,
            api,
            client: reqwest::Client::new(),
            listens,
        };
        proxy.answers().await;
        proxy
            .asked(
                proxy
                    .client
                    .post(format!("{}/proxies", proxy.api))
                    .json(&json!({
                        "name": PROXY,
                        "listen": format!("0.0.0.0:{PROXY_PORT}"),
                        "upstream": format!("{HOST_OF_THE_TESTS}:{upstream_port}"),
                        "enabled": true,
                    })),
                StatusCode::CREATED,
            )
            .await;
        proxy
    }

    async fn answers(&self) {
        let mut last = None;
        for _ in 0..120 {
            match self
                .client
                .get(format!("{}/version", self.api))
                .timeout(ATTEMPT)
                .send()
                .await
            {
                Ok(answer) if answer.status() == StatusCode::OK => return,
                answer => last = Some(answer),
            }
            sleep(Duration::from_millis(250)).await;
        }
        panic!("Toxiproxy at {} did not answer: {last:?}", self.api);
    }

    pub async fn add(&self, toxic: Toxic) {
        self.asked(
            self.client
                .post(format!("{}/proxies/{PROXY}/toxics", self.api))
                .json(&toxic.body()),
            StatusCode::OK,
        )
        .await;
    }

    pub async fn remove(&self, toxic: Toxic) {
        self.asked(
            self.client.delete(format!(
                "{}/proxies/{PROXY}/toxics/{}",
                self.api,
                toxic.name()
            )),
            StatusCode::NO_CONTENT,
        )
        .await;
    }

    pub async fn toxics(&self) -> Vec<String> {
        let listed: Value = self
            .client
            .get(format!("{}/proxies/{PROXY}/toxics", self.api))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        listed
            .as_array()
            .unwrap()
            .iter()
            .map(|toxic| toxic["name"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn asked(&self, request: reqwest::RequestBuilder, expected: StatusCode) {
        let response = request.send().await.unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        assert_eq!(status, expected, "{body}");
    }
}
