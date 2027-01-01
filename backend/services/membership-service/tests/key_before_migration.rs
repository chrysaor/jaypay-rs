mod support;

use std::{process::Stdio, time::Duration};

use membership_service::{adapter::vault::Aes, application::Encryption};
use support::{Postgres, Vault, generated};
use tokio::{process::Command, time::timeout};

fn base_command() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_membership-service"));
    command
        .env_clear()
        .env("SERVICE_IDENTITY", "declared")
        .env("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:9")
        .env("CUSTOMER_ACCOUNTS_URL", "http://127.0.0.1:9")
        .env("CUSTOMER_ACCOUNTS_CLIENT_SECRET", generated(32));
    command
}

fn service(key: &str, fixture: &str) -> Command {
    let mut command = base_command();
    command
        .env("MEMBERSHIP_KEY_SOURCE", "aws")
        .env("MEMBERSHIP_KEY_ENVIRONMENT", "dev")
        .env("MEMBERSHIP_KEY_FIXTURE", fixture)
        .env("MEMBERSHIP_ENCRYPTION_KEY", key);
    command
}

async fn rejected(mut command: Command, key: &str, sensitive: &str, expected: &str) {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let ended = timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .expect("membership-service did not stop")
        .unwrap();
    assert!(!ended.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&ended.stdout),
        String::from_utf8_lossy(&ended.stderr)
    );
    assert!(!output.contains(key));
    assert!(!output.contains(sensitive));
    assert!(output.contains(expected), "expected {expected}");
}

#[tokio::test]
async fn only_one_complete_source_can_reach_database_configuration() {
    let key = generated(32);
    let fixture = Aes::new(&key).unwrap().seal("jaypay:membership-key:v1:dev");
    let service = || service(&key, &fixture);
    let conflict = "invalid or conflicting membership key sources";
    for name in ["VAULT_TOKEN", "VAULT_ADDR"] {
        let mut mixed = service();
        mixed.env(name, "");
        rejected(mixed, &key, &fixture, conflict).await;
    }
    for source in ["vault", "unknown", ""] {
        let mut invalid = service();
        invalid.env("MEMBERSHIP_KEY_SOURCE", source);
        rejected(invalid, &key, &fixture, conflict).await;
    }
    let mut implicit = service();
    implicit.env_remove("MEMBERSHIP_KEY_SOURCE");
    rejected(implicit, &key, &fixture, conflict).await;
    let mut incomplete = service();
    incomplete.env_remove("MEMBERSHIP_KEY_FIXTURE");
    rejected(
        incomplete,
        &key,
        &fixture,
        "MEMBERSHIP_KEY_FIXTURE is not set",
    )
    .await;
    let mut wrong_environment = service();
    wrong_environment.env("MEMBERSHIP_KEY_ENVIRONMENT", "prod");
    rejected(
        wrong_environment,
        &key,
        &fixture,
        "membership key verification failed",
    )
    .await;
    rejected(service(), &key, &fixture, "DATABASE_URL is not set").await;
}

#[tokio::test]
async fn the_wrong_key_stops_the_real_service_before_the_first_migration() {
    let postgres = Postgres::start().await;
    let original = generated(32);
    let candidate = generated(32);
    let fixture = Aes::new(&original)
        .unwrap()
        .seal("jaypay:membership-key:v1:dev");
    let mut command = service(&candidate, &fixture);
    command
        .env("DATABASE_URL", &postgres.url)
        .env("DATABASE_PASSWORD", generated(32));
    rejected(
        command,
        &candidate,
        &fixture,
        "membership key verification failed",
    )
    .await;
    let untouched: bool =
        sqlx::query_scalar("SELECT NOT EXISTS (SELECT FROM pg_tables WHERE schemaname = 'public')")
            .fetch_one(postgres.database().await.pool())
            .await
            .unwrap();
    assert!(untouched, "startup created tables with an unverified key");
}

#[tokio::test]
async fn the_existing_vault_configuration_still_reaches_the_database_step() {
    let vault = Vault::holding(generated(32));
    let address = vault.start().await;
    for source in [None, Some("vault")] {
        let mut command = base_command();
        command
            .env("VAULT_ADDR", address.as_str())
            .env("VAULT_TOKEN", &vault.token);
        if let Some(source) = source {
            command.env("MEMBERSHIP_KEY_SOURCE", source);
        }
        rejected(command, &vault.key, &vault.token, "DATABASE_URL is not set").await;
    }
}

#[tokio::test]
async fn kubernetes_needs_projected_credentials_and_accepts_no_second_source() {
    let key = generated(32);
    for environment in ["dev", "prod"] {
        let fixture = Aes::new(&key)
            .unwrap()
            .seal(&format!("jaypay:membership-key:v1:{environment}"));
        let named = || {
            let mut command = base_command();
            command
                .env("MEMBERSHIP_KEY_SOURCE", "kubernetes")
                .env("MEMBERSHIP_KEY_ENVIRONMENT", environment)
                .env("MEMBERSHIP_KEY_FIXTURE", &fixture)
                .env("MEMBERSHIP_KEY_NAME", "membership-key-v1")
                .env("MEMBERSHIP_KEY_UID", uuid::Uuid::new_v4().to_string());
            command
        };
        for name in ["VAULT_TOKEN", "VAULT_ADDR", "MEMBERSHIP_ENCRYPTION_KEY"] {
            let mut mixed = named();
            mixed.env(name, &key);
            rejected(
                mixed,
                &key,
                &fixture,
                "invalid or conflicting membership key sources",
            )
            .await;
        }
        rejected(
            named(),
            &key,
            &fixture,
            "membership key verification failed",
        )
        .await;
    }
}

#[tokio::test]
async fn kubernetes_settings_conflict_with_injected_and_vault_sources() {
    let key = generated(32);
    let fixture = Aes::new(&key).unwrap().seal("jaypay:membership-key:v1:dev");
    let conflict = "invalid or conflicting membership key sources";
    for name in ["MEMBERSHIP_KEY_NAME", "MEMBERSHIP_KEY_UID"] {
        let mut injected = service(&key, &fixture);
        injected.env(name, "");
        rejected(injected, &key, &fixture, conflict).await;
        for source in [None, Some("vault")] {
            let mut vault = base_command();
            if let Some(source) = source {
                vault.env("MEMBERSHIP_KEY_SOURCE", source);
            }
            vault.env(name, "");
            rejected(vault, &key, &fixture, conflict).await;
        }
    }
}
