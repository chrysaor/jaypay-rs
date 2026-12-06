mod support;

use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
use jaypay_common::{http_client::HttpClient, metrics::Metrics};
use membership_service::{
    adapter::vault::{Aes, read_key},
    application::Encryption,
};
use support::{TEST_TIMEOUT, Vault, generated, listener, url};

fn client() -> HttpClient {
    HttpClient::new("test-caller", Metrics::default(), TEST_TIMEOUT).unwrap()
}

#[test]
fn a_key_of_16_24_or_32_bytes_seals_an_email_that_only_it_opens() {
    for length in [16, 24, 32] {
        let aes = Aes::new(&generated(length)).unwrap();
        let sealed = aes.seal("kim@example.com");
        assert_ne!(sealed, aes.seal("kim@example.com"));
        assert_eq!(aes.open(&sealed).as_deref(), Some("kim@example.com"));
        assert_eq!(Aes::new(&generated(length)).unwrap().open(&sealed), None);
    }
}

#[test]
fn a_key_of_another_length_is_refused_as_java_refuses_it() {
    for (key, bytes) in [
        (generated(15), 15),
        (generated(33), 33),
        ("\u{e9}".repeat(9), 18),
    ] {
        assert_eq!(
            Aes::new(&key).err().map(|refused| refused.to_string()),
            Some(format!("AES key must be 16, 24 or 32 bytes, got {bytes}"))
        );
    }
}

#[test]
fn a_sealed_email_is_base64_of_the_nonce_the_ciphertext_and_the_tag() {
    let aes = Aes::new(&generated(32)).unwrap();
    let sealed = aes.seal("kim@example.com");

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&sealed)
        .unwrap();
    assert_eq!(bytes.len(), 12 + "kim@example.com".len() + 16);
    assert_eq!(
        aes.open(&STANDARD_NO_PAD.encode(&bytes)).as_deref(),
        Some("kim@example.com")
    );
    assert_eq!(aes.open(&STANDARD_NO_PAD.encode(&bytes[..27])), None);
    assert_eq!(aes.open("kim@example.com"), None);
}

#[tokio::test]
async fn the_key_is_read_from_the_kv_2_secret_the_vault_script_writes() {
    let vault = Vault::holding(generated(24));
    let addr = vault.start().await;

    let key = read_key(&client(), &vault.settings(addr)).await.unwrap();

    assert_eq!(key, vault.key);
}

#[tokio::test]
async fn a_vault_that_does_not_give_the_key_stops_the_start() {
    let vault = Vault::holding(generated(32));
    let addr = vault.start().await;
    let mut refused = vault.settings(addr);
    refused.token = generated(26);
    let closed = vault.settings(url(listener().await.local_addr().unwrap()));
    let mut missing = vault.settings(vault.start().await);
    missing.addr = missing.addr.join("elsewhere/").unwrap();

    for settings in [refused, closed] {
        assert_eq!(
            read_key(&client(), &settings)
                .await
                .err()
                .map(|failed| failed.to_string()),
            Some(
                "Cannot read the encryption key from Vault at kv-v1/data/encrypt/dbkey".to_owned()
            )
        );
    }
    assert_eq!(
        read_key(&client(), &missing)
            .await
            .err()
            .map(|failed| failed.to_string()),
        Some("Vault has no field key in kv-v1/data/encrypt/dbkey".to_owned())
    );
}
