use std::{
    error::Error,
    fmt,
    time::{Duration, Instant},
};

use aes_gcm::{
    Aes128Gcm, Aes256Gcm, AesGcm, KeyInit, Nonce,
    aead::{Aead, Generate},
    aes::{Aes192, cipher::consts::U12},
};
use base64::{
    Engine,
    alphabet::STANDARD,
    engine::{
        DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig,
        general_purpose::STANDARD as ENCODER,
    },
};
use jaypay_common::http_client::{HttpClient, Method, Url};
use serde_json::Value;
use tokio::time::sleep;
use tracing::{info, warn};

use crate::application::Encryption;

pub const SECRET_PATH: &str = "kv-v1/data/encrypt/dbkey";
const KEY_RETRY: Duration = Duration::from_secs(1);
const NONCE_LENGTH: usize = 12;
const TAG_LENGTH: usize = 16;
const DECODER: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

#[derive(Clone)]
pub struct VaultSettings {
    pub addr: Url,
    pub token: String,
}

impl fmt::Debug for VaultSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("VaultSettings")
            .field("addr", &self.addr.as_str())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum KeyNotRead {
    Unanswered,
    Missing,
}

impl fmt::Display for KeyNotRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unanswered => write!(
                f,
                "Cannot read the encryption key from Vault at {SECRET_PATH}"
            ),
            Self::Missing => write!(f, "Vault has no field key in {SECRET_PATH}"),
        }
    }
}

impl Error for KeyNotRead {}

pub async fn read_key_within(
    client: &HttpClient,
    vault: &VaultSettings,
    wait: Duration,
) -> Result<String, KeyNotRead> {
    let started = Instant::now();
    loop {
        match read_key(client, vault).await {
            Ok(key) => {
                if started.elapsed() >= KEY_RETRY {
                    info!(
                        waited_ms =
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                        "Vault gives the encryption key"
                    );
                }
                return Ok(key);
            }
            Err(failure) if started.elapsed() < wait => {
                warn!(%failure, "Vault does not give the encryption key yet, trying again");
                sleep(KEY_RETRY).await;
            }
            Err(failure) => return Err(failure),
        }
    }
}

pub async fn read_key(client: &HttpClient, vault: &VaultSettings) -> Result<String, KeyNotRead> {
    let reply = client
        .exchange(
            Method::GET,
            &vault.addr,
            "/v1/kv-v1/data/encrypt/data/dbkey",
            &[],
            |request| request.header("X-Vault-Token", &vault.token),
        )
        .await
        .map_err(|_| KeyNotRead::Unanswered)?;
    if reply.status.as_u16() == 404 {
        return Err(KeyNotRead::Missing);
    }
    if !reply.status.is_success() {
        return Err(KeyNotRead::Unanswered);
    }
    let secret: Value = serde_json::from_slice(&reply.body).map_err(|_| KeyNotRead::Unanswered)?;
    secret["data"]["data"]["key"]
        .as_str()
        .map(str::to_owned)
        .ok_or(KeyNotRead::Missing)
}

#[derive(Debug, PartialEq, Eq)]
pub struct KeyRefused(usize);

impl fmt::Display for KeyRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AES key must be 16, 24 or 32 bytes, got {}", self.0)
    }
}

impl Error for KeyRefused {}

pub enum Aes {
    Bits128(Aes128Gcm),
    Bits192(AesGcm<Aes192, U12>),
    Bits256(Aes256Gcm),
}

impl Aes {
    pub fn new(key: &str) -> Result<Self, KeyRefused> {
        let bytes = key.as_bytes();
        let refused = || KeyRefused(bytes.len());
        match bytes.len() {
            16 => Aes128Gcm::new_from_slice(bytes)
                .map(Self::Bits128)
                .map_err(|_| refused()),
            24 => AesGcm::new_from_slice(bytes)
                .map(Self::Bits192)
                .map_err(|_| refused()),
            32 => Aes256Gcm::new_from_slice(bytes)
                .map(Self::Bits256)
                .map_err(|_| refused()),
            _ => Err(refused()),
        }
    }

    pub fn verified(key: &str, environment: &str, fixture: &str) -> Result<Self, &'static str> {
        const FAILED: &str = "membership key verification failed";
        if !matches!(environment, "dev" | "prod") {
            return Err(FAILED);
        }
        let cipher = Self::new(key).map_err(|_| FAILED)?;
        let expected = format!("jaypay:membership-key:v1:{environment}");
        if cipher.open(fixture).as_deref() != Some(expected.as_str()) {
            return Err(FAILED);
        }
        Ok(cipher)
    }

    fn apply(&self, nonce: &Nonce<U12>, text: &[u8], seal: bool) -> Option<Vec<u8>> {
        let done = match (self, seal) {
            (Self::Bits128(cipher), true) => cipher.encrypt(nonce, text),
            (Self::Bits128(cipher), false) => cipher.decrypt(nonce, text),
            (Self::Bits192(cipher), true) => cipher.encrypt(nonce, text),
            (Self::Bits192(cipher), false) => cipher.decrypt(nonce, text),
            (Self::Bits256(cipher), true) => cipher.encrypt(nonce, text),
            (Self::Bits256(cipher), false) => cipher.decrypt(nonce, text),
        };
        done.ok()
    }
}

impl Encryption for Aes {
    fn seal(&self, plain: &str) -> String {
        let nonce = Nonce::<U12>::generate();
        let sealed = self
            .apply(&nonce, plain.as_bytes(), true)
            .expect("AES-GCM seals any text a request can carry");
        let mut bytes = nonce.to_vec();
        bytes.extend_from_slice(&sealed);
        ENCODER.encode(bytes)
    }

    fn open(&self, sealed: &str) -> Option<String> {
        let bytes = DECODER.decode(sealed).ok()?;
        if bytes.len() < NONCE_LENGTH + TAG_LENGTH {
            return None;
        }
        let (nonce, text) = bytes.split_at(NONCE_LENGTH);
        let nonce = Nonce::<U12>::try_from(nonce).ok()?;
        Some(String::from_utf8_lossy(&self.apply(&nonce, text, false)?).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_original_writer_proves_the_key_and_the_environment() {
        for length in [16, 24, 32] {
            let generated = || uuid::Uuid::new_v4().simple().to_string()[..length].to_owned();
            let key = generated();
            let writer = Aes::new(&key).unwrap();
            let fixture = writer.seal("jaypay:membership-key:v1:prod");
            let candidate = Aes::verified(&key, "prod", &fixture).unwrap();
            let email = "member@example.invalid";
            assert_eq!(writer.open(&candidate.seal(email)).as_deref(), Some(email));
            assert!(Aes::verified(&generated(), "prod", &fixture).is_err());
            assert!(Aes::verified(&key, "dev", &fixture).is_err());
            assert!(Aes::verified(&key, "prod", &writer.seal(email)).is_err());
            assert!(Aes::verified(&key, "prod", "").is_err());
            let other = writer.seal("jaypay:membership-key:v1:local");
            assert!(Aes::verified(&key, "local", &other).is_err());
        }
    }

    #[test]
    fn the_vault_settings_are_printed_without_the_token() {
        let token = std::process::id().to_string().repeat(4);
        let settings = VaultSettings {
            addr: Url::parse("http://vault:8200").unwrap(),
            token: token.clone(),
        };

        let printed = format!("{settings:?}");

        assert!(printed.contains("vault:8200"), "{printed}");
        assert!(!printed.contains(&token), "{printed}");
    }
}
