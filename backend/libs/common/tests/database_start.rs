mod support;

use std::time::{Duration, Instant};

use jaypay_common::{database::Database, metrics::Metrics};
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    time::sleep,
};

async fn forward_after(wait: Duration, port: u16, to: String) {
    sleep(wait).await;
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    loop {
        let (mut client, _) = listener.accept().await.unwrap();
        let to = to.clone();
        tokio::spawn(async move {
            let mut server = TcpStream::connect(to).await.unwrap();
            let _ = copy_bidirectional(&mut client, &mut server).await;
        });
    }
}

#[tokio::test]
async fn a_service_that_starts_before_its_database_connects_once_the_database_answers() {
    let (container, _database) = support::postgres().await;
    let postgres = container.get_host_port_ipv4(5432).await.unwrap();
    let late = support::free_port();
    tokio::spawn(forward_after(
        Duration::from_millis(1500),
        late,
        format!("127.0.0.1:{postgres}"),
    ));
    let started = Instant::now();

    let database = Database::connect_within(
        &format!("postgres://jaypay@127.0.0.1:{late}/consumer"),
        None,
        &Metrics::default(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();

    assert!(database.is_up().await);
    assert!(started.elapsed() >= Duration::from_millis(1500));
}

#[tokio::test]
async fn a_database_that_never_answers_ends_the_start_after_the_wait() {
    let nowhere = support::free_port();
    let started = Instant::now();

    let refused = Database::connect_within(
        &format!("postgres://jaypay@127.0.0.1:{nowhere}/consumer"),
        None,
        &Metrics::default(),
        Duration::from_secs(2),
    )
    .await;

    assert!(matches!(refused, Err(sqlx::Error::Io(_))), "{refused:?}");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(2) && waited < Duration::from_secs(10),
        "{waited:?}"
    );
}

#[tokio::test]
async fn a_database_that_refuses_the_service_ends_the_start_at_once() {
    let (container, _database) = support::postgres().await;
    let postgres = container.get_host_port_ipv4(5432).await.unwrap();
    let started = Instant::now();

    let refused = Database::connect_within(
        &format!("postgres://jaypay@127.0.0.1:{postgres}/no_such_database"),
        None,
        &Metrics::default(),
        Duration::from_secs(30),
    )
    .await;

    assert!(
        matches!(refused, Err(sqlx::Error::Database(_))),
        "{refused:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

async fn silent_then_forward(silent_for: Duration, listener: TcpListener, to: String) {
    let started = Instant::now();
    let mut held = Vec::new();
    loop {
        let (mut client, _) = listener.accept().await.unwrap();
        if started.elapsed() < silent_for {
            held.push(client);
            continue;
        }
        let to = to.clone();
        tokio::spawn(async move {
            let mut server = TcpStream::connect(to).await.unwrap();
            let _ = copy_bidirectional(&mut client, &mut server).await;
        });
    }
}

#[tokio::test]
async fn a_connection_that_gets_no_answer_is_given_up_and_tried_again() {
    let (container, _database) = support::postgres().await;
    let postgres = container.get_host_port_ipv4(5432).await.unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(silent_then_forward(
        Duration::from_millis(500),
        listener,
        format!("127.0.0.1:{postgres}"),
    ));
    let started = Instant::now();

    let database = Database::connect_within(
        &format!("postgres://jaypay@127.0.0.1:{port}/consumer"),
        None,
        &Metrics::default(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();

    assert!(database.is_up().await);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(2) && waited < Duration::from_secs(10),
        "{waited:?}"
    );
}

#[tokio::test]
async fn a_database_that_takes_connections_and_never_answers_ends_the_start_after_the_wait() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(silent_then_forward(
        Duration::from_secs(3600),
        listener,
        String::new(),
    ));
    let started = Instant::now();

    let silent = Database::connect_within(
        &format!("postgres://jaypay@127.0.0.1:{port}/consumer"),
        None,
        &Metrics::default(),
        Duration::from_secs(3),
    )
    .await;

    assert!(matches!(silent, Err(sqlx::Error::Io(_))), "{silent:?}");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(3) && waited < Duration::from_secs(10),
        "{waited:?}"
    );
}
