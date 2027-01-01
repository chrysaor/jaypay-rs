mod support;

use jaypay_common::{database::Database, metrics::Metrics};
use membership_service::{
    Memberships,
    adapter::vault::Aes,
    application::Encryption,
    domain::{ChangedBy, MembershipId, SignUp},
    memberships_with_cipher,
};
use support::{Membership, Postgres, TEST_TIMEOUT, account_settings, generated, id, password};
use testcontainers::core::ExecCommand;

async fn run(postgres: &Postgres, command: &[&str]) {
    let mut step = postgres
        .container
        .exec(ExecCommand::new(command.iter().copied()))
        .await
        .unwrap();
    let error = step.stderr_to_vec().await.unwrap();
    assert_eq!(
        step.exit_code().await.unwrap(),
        Some(0),
        "{}: {}",
        command[0],
        String::from_utf8_lossy(&error)
    );
}

async fn restore(postgres: &Postgres) -> Database {
    let archive = "/tmp/membership.dump";
    run(
        postgres,
        &[
            "pg_dump",
            "-U",
            "jaypay",
            "-Fc",
            "-f",
            archive,
            "membership",
        ],
    )
    .await;
    run(postgres, &["createdb", "-U", "jaypay", "recovered"]).await;
    run(
        postgres,
        &[
            "pg_restore",
            "-U",
            "jaypay",
            "-d",
            "recovered",
            "--single-transaction",
            "--exit-on-error",
            archive,
        ],
    )
    .await;
    let host = postgres.url.strip_suffix("/membership").unwrap();
    Database::connect(&format!("{host}/recovered"), None, &Metrics::default())
        .await
        .unwrap()
}

async fn check_email(reader: &Memberships, member: MembershipId, expected: &str) {
    let found = reader.find(member).await.unwrap().unwrap();
    assert_eq!(found.email.as_deref(), Some(expected));
}

#[tokio::test]
async fn rollback_and_backup_restore_read_members_from_before_and_after_cutover() {
    let writer = Membership::start().await;
    let before = "before@example.invalid";
    let after = "after@example.invalid";
    let first = MembershipId::new(id(&writer.sign_up("First", before, "Seoul", false).await));
    let fixture = Aes::new(&writer.vault.key)
        .unwrap()
        .seal("jaypay:membership-key:v1:dev");
    let candidate = memberships_with_cipher(
        writer.database.clone(),
        account_settings(writer.keycloak.start().await),
        Aes::verified(&writer.vault.key, "dev", &fixture).unwrap(),
        Metrics::default(),
        TEST_TIMEOUT,
    )
    .unwrap();

    check_email(&candidate, first, before).await;
    let second = candidate
        .register(
            SignUp {
                name: "Second".to_owned(),
                email: after.to_owned(),
                password: password(),
                address: "Seoul".to_owned(),
                corp: false,
            },
            ChangedBy::Member,
        )
        .await
        .unwrap()
        .id;
    assert_ne!(first, second);
    check_email(&writer.memberships, second, after).await;
    drop(candidate);

    assert!(Aes::verified(&generated(writer.vault.key.len()), "dev", &fixture).is_err());
    check_email(&writer.memberships, first, before).await;
    check_email(&writer.memberships, second, after).await;

    let rollback = membership_service::memberships(
        writer.database.clone(),
        account_settings(writer.keycloak.start().await),
        writer.vault.settings(writer.vault.start().await),
        Metrics::default(),
        TEST_TIMEOUT,
    )
    .await
    .unwrap();
    check_email(&rollback, first, before).await;
    check_email(&rollback, second, after).await;

    let restored = memberships_with_cipher(
        restore(&writer.postgres).await,
        account_settings(writer.keycloak.start().await),
        Aes::verified(&writer.vault.key, "dev", &fixture).unwrap(),
        Metrics::default(),
        TEST_TIMEOUT,
    )
    .unwrap();
    check_email(&restored, first, before).await;
    check_email(&restored, second, after).await;
}
