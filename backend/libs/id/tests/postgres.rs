use std::time::Duration;

use jaypay_id::{PaymentPublicId, RemittancePublicId};
use sqlx::{Connection, PgConnection};
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::AsyncRunner,
};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

const POSTGRES: &str = "postgres";
const POSTGRES_TAG: &str =
    "18.7-alpine3.24@sha256:0115267ab5a509022df9319c77be365cef335adb71556c75f60f5360ee247e71";
const ATTEMPT: Duration = Duration::from_secs(2);

async fn postgres() -> (ContainerAsync<GenericImage>, PgConnection) {
    let container = GenericImage::new(POSTGRES, POSTGRES_TAG)
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stderr("listening on IPv4 address"))
        .with_env_var("POSTGRES_HOST_AUTH_METHOD", "trust")
        .with_env_var("POSTGRES_USER", "jaypay")
        .with_env_var("POSTGRES_DB", "ids")
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let url = format!("postgres://jaypay@127.0.0.1:{port}/ids");
    for _ in 0..120 {
        if let Ok(Ok(connection)) = timeout(ATTEMPT, PgConnection::connect(&url)).await {
            return (container, connection);
        }
        sleep(Duration::from_millis(250)).await;
    }
    panic!("PostgreSQL did not take a connection");
}

#[tokio::test]
async fn a_uuid_column_holds_a_public_id_without_its_prefix() {
    let (_container, mut connection) = postgres().await;
    sqlx::query("CREATE TABLE payment (id bigint PRIMARY KEY, public_id uuid UNIQUE)")
        .execute(&mut connection)
        .await
        .unwrap();
    let id = PaymentPublicId::generate();

    sqlx::query("INSERT INTO payment (id, public_id) VALUES (1, $1), (2, NULL)")
        .bind(id)
        .execute(&mut connection)
        .await
        .unwrap();

    let stored: Uuid = sqlx::query_scalar("SELECT public_id FROM payment WHERE id = 1")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(stored, id.as_uuid());
    let read: PaymentPublicId = sqlx::query_scalar("SELECT public_id FROM payment WHERE id = 1")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(read, id);
    let as_text: PaymentPublicId = sqlx::raw_sql("SELECT public_id FROM payment WHERE id = 1")
        .fetch_one(&mut connection)
        .await
        .map(|row| sqlx::Row::get(&row, 0))
        .unwrap();
    assert_eq!(as_text, id);
    let found: i64 = sqlx::query_scalar("SELECT id FROM payment WHERE public_id = $1")
        .bind(id)
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(found, 1);
    let none: Option<PaymentPublicId> =
        sqlx::query_scalar("SELECT public_id FROM payment WHERE id = 2")
            .fetch_one(&mut connection)
            .await
            .unwrap();
    assert_eq!(none, None);
}

#[tokio::test]
async fn a_row_with_a_uuid_of_another_version_is_an_error_of_the_read() {
    let (_container, mut connection) = postgres().await;
    let v4 = Uuid::new_v4();

    let payment = sqlx::query_scalar::<_, PaymentPublicId>("SELECT $1::uuid")
        .bind(v4)
        .fetch_one(&mut connection)
        .await;
    let remittance = sqlx::query_scalar::<_, RemittancePublicId>("SELECT $1::uuid")
        .bind(v4)
        .fetch_one(&mut connection)
        .await;
    let nil = sqlx::query_scalar::<_, RemittancePublicId>("SELECT $1::uuid")
        .bind(Uuid::nil())
        .fetch_one(&mut connection)
        .await;

    assert!(
        matches!(payment, Err(sqlx::Error::ColumnDecode { .. })),
        "{payment:?}"
    );
    assert_eq!(remittance.unwrap().as_uuid(), v4);
    assert!(
        matches!(nil, Err(sqlx::Error::ColumnDecode { .. })),
        "{nil:?}"
    );
}

#[tokio::test]
async fn a_column_that_is_not_a_uuid_does_not_give_a_public_id() {
    let (_container, mut connection) = postgres().await;

    let read = sqlx::query_scalar::<_, PaymentPublicId>("SELECT $1::text")
        .bind(PaymentPublicId::generate().to_string())
        .fetch_one(&mut connection)
        .await;

    assert!(
        matches!(read, Err(sqlx::Error::ColumnDecode { .. })),
        "{read:?}"
    );
}
