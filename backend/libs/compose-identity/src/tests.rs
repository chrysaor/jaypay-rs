use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use uuid::Uuid;

use super::*;

struct Volume(PathBuf);

impl Volume {
    fn new(plan: Value) -> Self {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir_all(root.join("state")).unwrap();
        for name in [
            "gateway",
            "payment-service",
            "payment-service-jobs",
            "money-service",
            "traffic-generator",
        ] {
            fs::create_dir(root.join(name)).unwrap();
        }
        fs::write(root.join("plan.json"), plan.to_string()).unwrap();
        Self(root)
    }
}

impl Drop for Volume {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn claims(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap();
    let payload = URL_SAFE_NO_PAD
        .decode(text.split('.').nth(1).unwrap())
        .unwrap();
    serde_json::from_slice(&payload).unwrap()
}

#[test]
fn renewal_replaces_files_and_preserves_the_authority_on_restart() {
    let volume = Volume::new(json!({
        "payment-service": ["money-service"],
        "payment-service-jobs": ["money-service"],
        "gateway": ["money-service"],
        "money-service": []
    }));
    let root = &volume.0;
    publish(root, 1000).unwrap();
    let ca = root.join("money-service/identity/ca.crt");
    assert!(ca.is_file(), "missing receiver CA");
    let certificate = fs::read(&ca).unwrap();
    let service = root.join("payment-service/service-tokens/money-service");
    let job = root.join("payment-service-jobs/service-tokens/money-service");
    let gateway = root.join("gateway/service-tokens/money-service");
    assert_eq!(claims(&service)["aud"], "money-service");
    assert_eq!(claims(&job)["sub"], claims(&service)["sub"]);
    assert_eq!(claims(&service)["exp"], 1600);
    assert!(!root.join("gateway/identity").exists());
    assert!(!root.join("payment-service-jobs/identity").exists());
    assert_eq!(
        fs::metadata(&gateway).unwrap().permissions().mode() & 0o777,
        0o644
    );
    assert_eq!(
        fs::metadata(&service).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let old = fs::File::open(&service).unwrap();
    publish(root, 1300).unwrap();
    let mut old = old;
    let mut text = String::new();
    std::io::Read::read_to_string(&mut old, &mut text).unwrap();
    assert!(text != fs::read_to_string(&service).unwrap());
    assert_eq!(claims(&service)["exp"], 1900);
    assert_eq!(fs::read(&ca).unwrap(), certificate);
}

#[test]
fn the_traffic_generator_checks_its_callers_and_is_no_audience() {
    let volume = Volume::new(json!({
        "traffic-generator": [],
        "money-service": [],
        "gateway": ["money-service"]
    }));
    let root = &volume.0;
    publish(root, 1000).unwrap();
    assert_eq!(
        claims(&root.join("traffic-generator/identity/token"))["sub"],
        "system:serviceaccount:local:traffic-generator"
    );
    assert!(root.join("traffic-generator/identity/ca.crt").is_file());
    assert_eq!(
        fs::read_dir(root.join("traffic-generator/service-tokens"))
            .unwrap()
            .count(),
        0
    );
    for plan in [
        json!({"traffic-generator": [], "gateway": ["traffic-generator"]}),
        json!({"traffic-generator": [], "money-service": ["traffic-generator"]}),
        json!({"traffic-generator-jobs": [], "money-service": []}),
    ] {
        let refused = Volume::new(plan);
        assert!(publish(&refused.0, 1000).is_err());
    }
}

#[test]
fn rejects_unsafe_names_before_writing_any_credentials() {
    for plan in [
        json!({"gateway":["../state"]}),
        json!({"../gateway":["money-service"]}),
        json!({"payment-service":["https://kubernetes.default.svc"]}),
        json!({"state":["money-service"]}),
        json!({}),
    ] {
        let volume = Volume::new(plan);
        assert!(publish(&volume.0, 1000).is_err());
        assert_eq!(fs::read_dir(volume.0.join("state")).unwrap().count(), 0);
    }
}

#[test]
fn discovery_requires_an_unexpired_api_token_from_this_authority() {
    let plan = json!({"money-service":[],"gateway":["money-service"]});
    let first = Volume::new(plan.clone());
    let second = Volume::new(plan);
    let publisher = publish(&first.0, 1000).unwrap();
    let public = publisher.authority.public_key();
    let api = fs::read_to_string(first.0.join("money-service/identity/token")).unwrap();
    let outgoing =
        fs::read_to_string(first.0.join("gateway/service-tokens/money-service")).unwrap();
    assert!(!public.authorize(&api, 999).unwrap());
    assert!(public.authorize(&api, 1000).unwrap());
    assert!(!public.authorize(&api, 1600).unwrap());
    assert!(!public.authorize(&outgoing, 1000).unwrap());
    let other = publish(&second.0, 1000).unwrap();
    assert!(other.authority.public_key().authorize(&api, 1000).is_err());
    assert!(publish(&first.0, 1300).is_err());
    drop(publisher);
    let restarted = publish(&first.0, 1300).unwrap();
    assert!(
        restarted
            .authority
            .public_key()
            .authorize(&api, 1300)
            .unwrap()
    );
}

#[test]
fn partial_renewal_never_marks_a_failed_batch_fresh() {
    let volume = Volume::new(json!({"money-service":[],"gateway":["money-service"]}));
    let publisher = publish(&volume.0, 1000).unwrap();
    let identity = volume.0.join("money-service/identity");
    let backup = identity.with_file_name("backup");
    fs::rename(&identity, &backup).unwrap();
    assert!(publisher.renew(&volume.0, 1300).is_err());
    let marker = volume.0.join("state/renewed");
    assert_eq!(fs::read_to_string(&marker).unwrap(), "1000");
    fs::rename(backup, identity).unwrap();
    publisher.renew(&volume.0, 1301).unwrap();
    assert_eq!(fs::read_to_string(marker).unwrap(), "1301");
}

#[test]
fn missing_authority_does_not_replace_an_existing_ca_or_renewal() {
    for removed in ["state/renewed", "money-service/identity/ca.crt"] {
        let volume = Volume::new(json!({"money-service":[]}));
        let root = &volume.0;
        publish(root, 1000).unwrap();
        let authority = root.join("state/authority.json");
        let retained = if removed == "state/renewed" {
            root.join("money-service/identity/ca.crt")
        } else {
            root.join("state/renewed")
        };
        let before = fs::read(&retained).unwrap();
        fs::remove_file(&authority).unwrap();
        fs::remove_file(root.join(removed)).unwrap();
        assert!(publish(root, 1300).is_err());
        assert!(!authority.exists());
        assert_eq!(fs::read(retained).unwrap(), before);
    }
}

#[test]
fn removing_an_audience_removes_its_tokens_and_interrupted_writes() {
    let volume = Volume::new(
        json!({"money-service":[],"payment-service":[],"gateway":["money-service","payment-service"]}),
    );
    let root = &volume.0;
    publish(root, 1000).unwrap();
    let tokens = root.join("gateway/service-tokens");
    let removed = tokens.join("payment-service");
    let pending = removed.with_extension("pending");
    fs::copy(&removed, &pending).unwrap();
    fs::write(
        root.join("plan.json"),
        json!({"money-service":[],"gateway":["money-service"]}).to_string(),
    )
    .unwrap();
    publish(root, 1300).unwrap();
    assert!(!removed.exists());
    assert!(!pending.exists());
    assert_eq!(claims(&tokens.join("money-service"))["exp"], 1900);
}

#[test]
fn token_cleanup_refuses_links_directories_and_unknown_files() {
    let volume = Volume::new(json!({"money-service":[],"gateway":["money-service"]}));
    let root = &volume.0;
    publish(root, 1000).unwrap();
    let tokens = root.join("gateway/service-tokens");
    let path = tokens.join("payment-service");
    let other = root.join("plan.json");
    let original = fs::read(&other).unwrap();
    std::os::unix::fs::symlink(&other, &path).unwrap();
    assert!(publish(root, 1300).is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read(&other).unwrap(), original);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(publish(root, 1300).is_err());
    fs::remove_dir(path).unwrap();
    let unknown = tokens.join("unrelated");
    fs::write(&unknown, []).unwrap();
    assert!(publish(root, 1300).is_err());
    assert!(unknown.is_file());
    assert_eq!(
        fs::read_to_string(root.join("state/renewed")).unwrap(),
        "1000"
    );
}
