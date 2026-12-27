use std::{fs, path::Path};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer};
use ring::{
    rand::SystemRandom,
    signature::{
        ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING as ES256, EcdsaKeyPair, KeyPair,
        UnparsedPublicKey,
    },
};
use rustls::{
    ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ISSUER, LIFETIME, Result, replace};

#[derive(Serialize, Deserialize)]
struct State {
    ca: String,
    certificate: Vec<u8>,
    tls: Vec<u8>,
    signing: Vec<u8>,
}

impl State {
    fn generate() -> Result<Self> {
        let root = rcgen::KeyPair::generate()?;
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "JayPay Compose CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = params.self_signed(&root)?.pem();
        let pair = rcgen::KeyPair::generate()?;
        let certificate = CertificateParams::new(vec![
            "kubernetes.default.svc".to_owned(),
            "127.0.0.1".to_owned(),
        ])?
        .signed_by(&pair, &Issuer::new(params, root))?;
        let signing = EcdsaKeyPair::generate_pkcs8(&ES256, &SystemRandom::new())
            .map_err(|_| "key generation failed")?;
        Ok(Self {
            ca,
            certificate: certificate.der().to_vec(),
            tls: pair.serialize_der(),
            signing: signing.as_ref().to_vec(),
        })
    }
}

pub struct Authority {
    pub ca: String,
    pub tls: ServerConfig,
    signing: EcdsaKeyPair,
}

impl Authority {
    pub fn load(directory: &Path) -> Result<Self> {
        let path = directory.join("authority.json");
        let state: State = if path.try_exists()? {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            let state = State::generate()?;
            replace(&path, serde_json::to_vec(&state)?, 0o600)?;
            fs::File::open(directory)?.sync_all()?;
            state
        };
        let signing = EcdsaKeyPair::from_pkcs8(&ES256, &state.signing, &SystemRandom::new())
            .map_err(|_| "invalid signing key")?;
        let tls = ServerConfig::builder_with_provider(
            rustls::crypto::aws_lc_rs::default_provider().into(),
        )
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(state.certificate)],
            PrivatePkcs8KeyDer::from(state.tls).into(),
        )?;
        Ok(Self {
            ca: state.ca,
            tls,
            signing,
        })
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey(self.signing.public_key().as_ref().to_vec())
    }

    pub fn sign(&self, subject: &str, audience: &str, at: u64) -> Result<String> {
        let header = json!({"alg":"ES256","typ":"JWT","kid":self.public_key().id()});
        let expires = at.checked_add(LIFETIME).ok_or("invalid time")?;
        let payload =
            json!({"iss":ISSUER,"sub":subject,"aud":audience,"iat":at,"nbf":at,"exp":expires});
        let message = format!(
            "{}.{}",
            B64.encode(header.to_string()),
            B64.encode(payload.to_string())
        );
        let signature = self
            .signing
            .sign(&SystemRandom::new(), message.as_bytes())
            .map_err(|_| "signing failed")?;
        Ok(format!("{message}.{}", B64.encode(signature.as_ref())))
    }
}

pub struct PublicKey(Vec<u8>);

impl PublicKey {
    fn id(&self) -> String {
        B64.encode(&self.0)
    }

    pub fn jwks(&self) -> Value {
        json!({"keys":[{
            "kty":"EC","crv":"P-256","use":"sig","alg":"ES256","kid":self.id(),
            "x":B64.encode(&self.0[1..33]),"y":B64.encode(&self.0[33..65])
        }]})
    }

    pub fn authorize(&self, bearer: &str, at: u64) -> Result<bool> {
        let (message, signature) = bearer.rsplit_once('.').ok_or("missing signature")?;
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.0)
            .verify(message.as_bytes(), &B64.decode(signature)?)
            .map_err(|_| "invalid signature")?;
        let (_, payload) = message.split_once('.').ok_or("missing claims")?;
        let claims: Value = serde_json::from_slice(&B64.decode(payload)?)?;
        Ok(claims["iss"] == ISSUER
            && claims["aud"] == ISSUER
            && claims["nbf"].as_u64().is_some_and(|start| start <= at)
            && claims["exp"].as_u64().is_some_and(|expires| expires > at))
    }
}
