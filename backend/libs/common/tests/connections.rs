use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

use axum::{Router, routing::get};
use jaypay_common::{
    metrics::Metrics,
    server::{App, answer},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
};

const ROUTES: usize = 60;
const CONNECTIONS: usize = 40;

struct CountsItsCopies(Arc<AtomicUsize>);

impl Clone for CountsItsCopies {
    fn clone(&self) -> Self {
        self.0.fetch_add(1, SeqCst);
        Self(self.0.clone())
    }
}

fn of_many_routes(copies: &Arc<AtomicUsize>) -> Router {
    (0..ROUTES).fold(Router::new(), |routes, route| {
        let counted = CountsItsCopies(copies.clone());
        routes.route(
            &format!("/route/{route}"),
            get(move || async move {
                let _held = counted;
                "answered"
            }),
        )
    })
}

async fn asked_once(port: u16) -> TcpStream {
    let mut connection = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    connection
        .write_all(b"GET /route/0 HTTP/1.1\r\nhost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut answered = Vec::new();
    while !answered.ends_with(b"answered") {
        assert_ne!(connection.read_buf(&mut answered).await.unwrap(), 0);
    }
    connection
}

#[tokio::test]
async fn a_connection_shares_the_routes_of_the_service_and_copies_none() {
    let copies = Arc::new(AtomicUsize::new(0));
    let app = App::new(of_many_routes(&copies), Metrics::default());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopping) = watch::channel(false);
    let served = tokio::spawn(answer(listener, app.service, stopping));
    let mut open = vec![asked_once(port).await];
    let before = copies.load(SeqCst);

    for _ in 0..CONNECTIONS {
        open.push(asked_once(port).await);
    }

    let of_each = (copies.load(SeqCst) - before) / CONNECTIONS;
    assert!(
        of_each < ROUTES / 4,
        "each connection copied {of_each} handlers of {ROUTES} routes"
    );
    drop(open);
    stop.send(true).unwrap();
    served.await.unwrap().unwrap();
}
