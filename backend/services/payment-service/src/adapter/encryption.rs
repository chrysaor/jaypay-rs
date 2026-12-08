use std::{error::Error, fmt};

use aes_gcm::{
    Aes128Gcm, Aes256Gcm, AesGcm, KeyInit, Nonce,
    aead::{Aead, Generate},
    aes::{Aes192, cipher::consts::U12},
};
use base64::{Engine, engine::general_purpose::STANDARD};

use crate::application::Encryption;

const NONCE_LENGTH: usize = 12;
const TAG_LENGTH: usize = 16;

#[derive(Debug)]
pub struct KeyRefused(usize);

impl fmt::Display for KeyRefused {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the webhook encryption key is {} bytes long, and AES-GCM takes 16, 24 or 32",
            self.0
        )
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
            .expect("AES-GCM seals a signing secret");
        let mut bytes = nonce.to_vec();
        bytes.extend_from_slice(&sealed);
        STANDARD.encode(bytes)
    }

    fn open(&self, sealed: &str) -> Option<String> {
        let bytes = STANDARD.decode(sealed).ok()?;
        if bytes.len() < NONCE_LENGTH + TAG_LENGTH {
            return None;
        }
        let (nonce, text) = bytes.split_at(NONCE_LENGTH);
        let nonce = Nonce::<U12>::try_from(nonce).ok()?;
        String::from_utf8(self.apply(&nonce, text, false)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generated(length: usize) -> String {
        let mut bytes = vec![0; length];
        getrandom::fill(&mut bytes).unwrap();
        bytes
            .iter()
            .map(|byte| char::from(b'a' + byte % 26))
            .collect()
    }

    #[test]
    fn a_sealed_text_opens_with_the_same_key_only_and_hides_the_text() {
        let plain = generated(40);
        for length in [16, 24, 32] {
            let aes = Aes::new(&generated(length)).unwrap();
            let sealed = aes.seal(&plain);

            assert!(!sealed.contains(&plain));
            assert_ne!(sealed, aes.seal(&plain));
            assert_eq!(aes.open(&sealed), Some(plain.clone()));
            assert_eq!(Aes::new(&generated(length)).unwrap().open(&sealed), None);
        }
        assert!(Aes::new(&generated(20)).is_err());
    }
}
