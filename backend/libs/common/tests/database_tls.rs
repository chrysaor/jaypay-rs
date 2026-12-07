mod support;

use std::{
    env::temp_dir,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    process,
    time::{Duration, Instant},
};

use jaypay_common::{database::Database, metrics::Metrics};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};

const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";
const ONLY_TLS: &str = "local all all trust\nhostssl all all all trust\n";
const START: &str = "cp /certs/server.pem /server.pem && cp /certs/server-private.pem /server-private.pem \
     && chown postgres /server.pem /server-private.pem && chmod 600 /server-private.pem \
     && exec docker-entrypoint.sh postgres -c ssl=on -c ssl_cert_file=/server.pem \
     -c ssl_key_file=/server-private.pem -c hba_file=/certs/pg_hba.conf";
const WAIT: Duration = Duration::from_secs(5);

struct Authority {
    issuer: Issuer<'static, KeyPair>,
    certificate: String,
}

fn authority() -> Authority {
    let pair = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let certificate = params.self_signed(&pair).unwrap().pem();
    Authority {
        issuer: Issuer::new(params, pair),
        certificate,
    }
}

fn written(name: &str, certificate: &str) -> PathBuf {
    let path = temp_dir().join(format!(
        "jaypay-{name}-{}-{}.pem",
        process::id(),
        support::free_port()
    ));
    fs::write(&path, certificate).unwrap();
    path
}

fn url(port: u16, query: &str) -> String {
    format!("postgres://jaypay@127.0.0.1:{port}/consumer{query}")
}

fn verified_by(port: u16, authority: &Path) -> String {
    url(
        port,
        &format!("?sslmode=verify-full&sslrootcert={}", authority.display()),
    )
}

async fn postgres_that_accepts_only_tls() -> (ContainerAsync<GenericImage>, u16, PathBuf) {
    let authority = authority();
    let pair = KeyPair::generate().unwrap();
    let server = CertificateParams::new(vec!["127.0.0.1".to_owned()])
        .unwrap()
        .signed_by(&pair, &authority.issuer)
        .unwrap();
    let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
        .with_entrypoint("sh")
        .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
        .with_mapped_port(support::free_port(), 5432.tcp())
        .with_cmd(["-c", START])
        .with_copy_to("/certs/server.pem", server.pem().into_bytes())
        .with_copy_to(
            "/certs/server-private.pem",
            pair.serialize_pem().into_bytes(),
        )
        .with_copy_to("/certs/pg_hba.conf", ONLY_TLS.as_bytes().to_vec())
        .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
        .with_env_var("POSTGRES_USER", "jaypay")
        .with_env_var("POSTGRES_DB", "consumer")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let trusted = written("authority", &authority.certificate);
    let verified = verified_by(port, &trusted);
    let mut last = None;
    for _ in 0..40 {
        match timeout(WAIT, PgConnection::connect(&verified)).await {
            Ok(Ok(connection)) => {
                connection.close().await.unwrap();
                return (container, port, trusted);
            }
            Ok(Err(failure)) => last = Some(failure.to_string()),
            Err(_) => last = Some("no answer".to_owned()),
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("the PostgreSQL that accepts only TLS never took a verified connection: {last:?}");
}

#[tokio::test]
async fn a_service_connects_over_tls_and_verifies_the_server_against_the_named_authority() {
    let (_container, port, trusted) = postgres_that_accepts_only_tls().await;

    let database = Database::connect_within(
        &verified_by(port, &trusted),
        None,
        &Metrics::default(),
        WAIT,
    )
    .await
    .unwrap();

    let encrypted: bool =
        sqlx::query_scalar("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert!(encrypted);
}

#[tokio::test]
async fn a_server_that_another_authority_signed_ends_the_start_at_once() {
    let (_container, port, _trusted) = postgres_that_accepts_only_tls().await;
    let another = written("another", &authority().certificate);
    let started = Instant::now();

    let refused = Database::connect_within(
        &verified_by(port, &another),
        None,
        &Metrics::default(),
        Duration::from_secs(30),
    )
    .await;

    assert!(
        matches!(&refused, Err(sqlx::Error::Io(failure)) if failure.kind() == ErrorKind::InvalidData),
        "{refused:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn a_service_that_asks_for_no_tls_is_refused_by_a_database_that_accepts_only_tls() {
    let (_container, port, _trusted) = postgres_that_accepts_only_tls().await;

    let refused = Database::connect_within(
        &url(port, "?sslmode=disable"),
        None,
        &Metrics::default(),
        Duration::from_secs(30),
    )
    .await;

    assert!(
        matches!(refused, Err(sqlx::Error::Database(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_url_without_sslmode_still_connects_to_a_database_without_tls() {
    let (container, _database) = support::postgres().await;
    let port = container.get_host_port_ipv4(5432).await.unwrap();

    let database = Database::connect_within(&url(port, ""), None, &Metrics::default(), WAIT)
        .await
        .unwrap();

    let encrypted: bool =
        sqlx::query_scalar("SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert!(!encrypted);
}
