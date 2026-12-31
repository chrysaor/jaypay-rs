use std::{
    fs,
    net::{SocketAddr, TcpListener},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

use axum::{Router, extract::Request, http::StatusCode, routing::post};
use jaypay_common::{
    metrics::Metrics,
    service_identity::{self, DirectPeer, Guard, Settings, TOKEN_HEADER, Verifier},
};
use tokio::{net::TcpStream, time};
use uuid::Uuid;

const MONEY: &str = "money-service";
const PAYMENT: &str = "payment-service";
const ROUTE: &str = "/ledger/payout-batches";

struct Stack {
    root: PathBuf,
    address: SocketAddr,
    issuer: Option<Child>,
}

impl Stack {
    async fn start() -> Self {
        let root = std::env::temp_dir().join(format!("compose-identity-{}", Uuid::new_v4()));
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let mut stack = Self {
            root,
            address,
            issuer: None,
        };
        for name in [
            "state",
            PAYMENT,
            MONEY,
            "banking-service",
            "payment-service-jobs",
            "gateway",
        ] {
            fs::create_dir(stack.root.join(name)).unwrap();
        }
        fs::write(
            stack.root.join("plan.json"),
            r#"{
                "payment-service":["money-service","banking-service"],
                "money-service":[],
                "banking-service":[],
                "payment-service-jobs":["money-service"],
                "gateway":["money-service"]
            }"#,
        )
        .unwrap();
        stack.restart().await;
        stack
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.issuer.take() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
    }

    async fn restart(&mut self) {
        self.stop();
        self.issuer = Some(
            Command::new(env!("CARGO_BIN_EXE_compose-identity"))
                .env_clear()
                .arg(&self.root)
                .arg(self.address.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        time::timeout(Duration::from_secs(10), async {
            loop {
                let child = self.issuer.as_mut().unwrap();
                assert_eq!(
                    child.try_wait().unwrap(),
                    None,
                    "issuer exited during startup"
                );
                if TcpStream::connect(self.address).await.is_ok() {
                    break;
                }
                time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("issuer did not listen");
    }

    fn credential(&self, caller: &str, audience: &str) -> String {
        let directory = self.root.join(caller).join("service-tokens");
        fs::read_to_string(directory.join(audience)).unwrap()
    }

    async fn receiver(&self) -> String {
        let directory = self.root.join(MONEY).join("identity");
        let read = |name: &str| {
            fs::read_to_string(directory.join(name))
                .unwrap()
                .trim()
                .to_owned()
        };
        let verifier = Verifier::new(Settings {
            audience: MONEY.to_owned(),
            namespace: read("namespace"),
            gateway: read("gateway"),
            api: format!("https://{}", self.address).parse().unwrap(),
            api_token: Some(directory.join("token")),
            ca: Some(directory.join("ca.crt")),
            keys_kept: Duration::from_secs(300),
            refetch_gap: Duration::ZERO,
        })
        .unwrap();
        let routes = Router::new().route(ROUTE, post(peer));
        let guard = Guard::proven(MONEY, &Metrics::default(), verifier);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, service_identity::guard(routes, guard))
                .await
                .unwrap()
        });
        format!("http://{address}{ROUTE}")
    }
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.stop();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

async fn peer(request: Request) -> StatusCode {
    assert!(!request.headers().contains_key(TOKEN_HEADER));
    match request.extensions().get::<DirectPeer>() {
        Some(peer) if peer.matches(MONEY, PAYMENT) => StatusCode::OK,
        Some(_) => StatusCode::FORBIDDEN,
        None => StatusCode::NO_CONTENT,
    }
}

async fn send(receiver: &str, credential: &str) -> StatusCode {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .post(receiver)
        .header(TOKEN_HEADER, credential.trim())
        .send()
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn only_the_payment_identity_for_this_stack_and_audience_is_the_direct_peer() {
    let mut stack = Stack::start().await;
    let other = Stack::start().await;
    let receiver = stack.receiver().await;
    let payment = stack.credential(PAYMENT, MONEY);
    let jobs = stack.credential("payment-service-jobs", MONEY);
    let (service, worker) = tokio::join!(send(&receiver, &payment), send(&receiver, &jobs));
    assert_eq!(service, StatusCode::OK);
    assert_eq!(worker, StatusCode::OK);
    assert_eq!(
        send(&receiver, &stack.credential("gateway", MONEY)).await,
        StatusCode::NO_CONTENT
    );
    let foreign = other.credential(PAYMENT, MONEY);
    assert_eq!(
        send(&other.receiver().await, &foreign).await,
        StatusCode::OK
    );
    for invalid in [foreign, stack.credential(PAYMENT, "banking-service")] {
        assert_eq!(send(&receiver, &invalid).await, StatusCode::UNAUTHORIZED);
    }

    let ca = stack.root.join(MONEY).join("identity/ca.crt");
    let original = fs::read(&ca).unwrap();
    stack.restart().await;
    assert!(fs::read(ca).unwrap() == original);
    assert_eq!(
        send(&stack.receiver().await, &payment).await,
        StatusCode::OK
    );
    assert_eq!(
        send(&receiver, &stack.credential(PAYMENT, MONEY)).await,
        StatusCode::OK
    );
}
