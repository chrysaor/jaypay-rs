use std::{fs, path::PathBuf, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

use super::read;
use crate::{adapter::vault::Aes, application::Encryption};

const NAME: &str = "membership-key-v1";
const FAILURE: &str = "membership key verification failed";

struct Case {
    dir: PathBuf,
    uid: String,
    fixture: String,
    object: Value,
    tls: TlsAcceptor,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn generated() -> String {
    Uuid::new_v4().simple().to_string()
}

impl Case {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(generated());
        fs::create_dir(&dir).unwrap();
        let pair = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        fs::write(dir.join("ca.crt"), pair.cert.pem()).unwrap();
        fs::write(dir.join("namespace"), "dev").unwrap();
        fs::write(dir.join("token"), generated()).unwrap();
        let config = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![pair.cert.der().clone()],
            PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der()).into(),
        )
        .unwrap();
        let key = format!(" {} ", &generated()[..30]);
        let uid = Uuid::new_v4().to_string();
        let fixture = Aes::new(&key).unwrap().seal("jaypay:membership-key:v1:dev");
        let object = json!({
            "apiVersion":"v1","kind":"Secret","type":"Opaque","immutable":true,
            "metadata":{"namespace":"dev-membership-keys","name":NAME,"uid":uid},
            "data":{"key":STANDARD.encode(key)}
        });
        Self {
            dir,
            uid,
            fixture,
            object,
            tls: TlsAcceptor::from(Arc::new(config)),
        }
    }

    async fn fetch(&self, replies: Vec<(u16, String)>) -> Result<Aes, &'static str> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("https://{}", listener.local_addr().unwrap());
        let serve = async {
            for (status, body) in replies {
                let (socket, _) = listener.accept().await.unwrap();
                let stream = self.tls.accept(socket).await.unwrap();
                let mut io = BufReader::new(stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(io.read_line(&mut headers).await.unwrap() > 0);
                }
                let token = fs::read_to_string(self.dir.join("token")).unwrap();
                assert!(headers.starts_with("GET /api/v1/namespaces/dev-membership-keys/secrets/membership-key-v1 HTTP/1.1\r\n"));
                assert!(
                    headers
                        .lines()
                        .any(|l| l == format!("authorization: Bearer {token}"))
                );
                fs::write(self.dir.join("token"), generated()).unwrap();
                let header = format!(
                    "HTTP/1.1 {status} Reply\r\nConnection: close\r\nLocation: {api}/other\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                io.write_all(header.as_bytes()).await.unwrap();
                let _ = io.write_all(body.as_bytes()).await;
                let _ = io.shutdown().await;
            }
        };
        let fetch = read("dev", NAME, &self.uid, &self.fixture, &self.dir, &api);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(12), async {
            tokio::join!(fetch, serve)
        })
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(10), listener.accept())
                .await
                .is_err()
        );
        result
    }
}

#[tokio::test]
async fn retries_with_the_new_projected_token_and_preserves_the_exact_bytes() {
    let case = Case::new();
    let cipher = case
        .fetch(vec![(503, String::new()), (200, case.object.to_string())])
        .await
        .unwrap();
    assert_eq!(
        cipher.open(&case.fixture).as_deref(),
        Some("jaypay:membership-key:v1:dev")
    );
}

#[tokio::test]
async fn redirects_denials_and_oversize_responses_stop_without_retry_or_disclosure() {
    let case = Case::new();
    for status in [302, 401, 403, 404] {
        assert_eq!(
            case.fetch(vec![(status, case.object.to_string())])
                .await
                .err(),
            Some(FAILURE)
        );
    }
    let body = format!("{}{}", case.object, " ".repeat(65536));
    assert_eq!(case.fetch(vec![(200, body)]).await.err(), Some(FAILURE));
}

#[tokio::test]
async fn rejects_a_replacement_wrong_environment_extra_data_and_bad_fixture() {
    let case = Case::new();
    for (field, value) in [
        ("/kind", json!("ConfigMap")),
        ("/apiVersion", json!("v2")),
        ("/metadata/uid", json!(Uuid::new_v4().to_string())),
        ("/metadata/name", json!("membership-key-v2")),
        ("/metadata/namespace", json!("prod-membership-keys")),
        ("/immutable", json!(false)),
        ("/type", json!("kubernetes.io/service-account-token")),
        ("/data/key", json!(STANDARD.encode(generated()))),
        ("/data/key", json!(STANDARD.encode([255; 32]))),
        ("/data/key", json!("!")),
        ("/data", json!({})),
    ] {
        let mut obj = case.object.clone();
        *obj.pointer_mut(field).unwrap() = value;
        assert_eq!(
            case.fetch(vec![(200, obj.to_string())]).await.err(),
            Some(FAILURE),
            "{field}"
        );
    }
    for field in ["data", "metadata"] {
        let mut obj = case.object.clone();
        obj[field][if field == "data" {
            "other"
        } else {
            "deletionTimestamp"
        }] = json!("2027-01-01T01:00:00Z");
        assert_eq!(
            case.fetch(vec![(200, obj.to_string())]).await.err(),
            Some(FAILURE)
        );
    }
}

#[tokio::test]
async fn invalid_coordinates_or_wrong_namespace_stop_before_any_request() {
    let case = Case::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("https://{}", listener.local_addr().unwrap());
    for (env, name, uid) in [
        ("dev", "membership-key-../x", &case.uid[..]),
        ("dev", "membership-key-", &case.uid),
        ("dev", NAME, "bad"),
        ("prod", NAME, &case.uid),
        ("other", NAME, &case.uid),
    ] {
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            read(env, name, uid, &case.fixture, &case.dir, &api),
        )
        .await
        .unwrap();
        assert_eq!(result.err(), Some(FAILURE));
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(10), listener.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn stops_after_three_transient_failures() {
    let case = Case::new();
    let replies = [429, 502, 504].map(|status| (status, String::new()));
    assert_eq!(case.fetch(replies.into()).await.err(), Some(FAILURE));
}

#[tokio::test]
async fn a_different_ca_rejects_the_server_before_http() {
    let case = Case::new();
    let other = Case::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = format!("https://{}", listener.local_addr().unwrap());
    let server = async {
        let (socket, _) = listener.accept().await.unwrap();
        assert!(other.tls.accept(socket).await.is_err());
    };
    let fetch = read("dev", NAME, &case.uid, &case.fixture, &case.dir, &api);
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(fetch, server)
    })
    .await
    .unwrap();
    assert_eq!(result.err(), Some(FAILURE));
}
