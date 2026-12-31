mod credentials;
mod server;

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    net::SocketAddr,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use credentials::Authority;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Plan = BTreeMap<String, Vec<String>>;

const NAMESPACE: &str = "local";
const GATEWAY: &str = "system:serviceaccount:envoy-gateway-system:envoy-local-gateway-";
const ISSUER: &str = "https://kubernetes.default.svc";
const LIFETIME: u64 = 600;

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn receiver(name: &str) -> bool {
    name != "gateway" && !name.ends_with("-jobs")
}

fn known_service(service: &str) -> bool {
    matches!(
        service,
        "banking-service"
            | "event-flow-service"
            | "membership-service"
            | "money-aggregation-service"
            | "money-query-service"
            | "money-service"
            | "payment-service"
            | "remittance-service"
            | "wallet-service"
    )
}

fn known_workload(name: &str) -> bool {
    name == "traffic-generator" || known_service(name.strip_suffix("-jobs").unwrap_or(name))
}

fn read_plan(root: &Path) -> Result<Plan> {
    let plan: Plan = serde_json::from_slice(&fs::read(root.join("plan.json"))?)?;
    if !plan.keys().any(|name| receiver(name)) {
        return Err("missing receiver".into());
    }
    for (name, audiences) in &plan {
        if name != "gateway" && !known_workload(name)
            || !fs::symlink_metadata(root.join(name))?.is_dir()
            || audiences
                .iter()
                .any(|a| !known_service(a) || !plan.contains_key(a))
        {
            return Err("invalid plan".into());
        }
    }
    Ok(plan)
}

fn replace(path: &Path, content: impl AsRef<[u8]>, mode: u32) -> Result<()> {
    let pending = path.with_extension("pending");
    if pending.try_exists()? {
        fs::remove_file(&pending)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&pending)?;
    file.write_all(content.as_ref())?;
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.sync_all()?;
    fs::rename(pending, path)?;
    Ok(())
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(entry) if entry.is_symlink() => Err("unexpected credential link".into()),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn remove_old_tokens(directory: &Path, audiences: &[String]) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "invalid token name")?;
        let audience = name.strip_suffix(".pending").unwrap_or(&name);
        if !entry.file_type()?.is_file() || !known_service(audience) {
            return Err("unexpected token path".into());
        }
        if !audiences.contains(&name) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn directory(path: &Path, mode: u32) -> Result<()> {
    if !present(path)? {
        fs::create_dir(path)?;
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err("invalid credentials directory".into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

struct Publisher {
    _lock: fs::File,
    plan: Plan,
    authority: Authority,
}

fn publish(root: &Path, at: u64) -> Result<Publisher> {
    let plan = read_plan(root)?;
    let state = root.join("state");
    let lock = fs::File::open(&state)?;
    lock.try_lock()?;
    if !present(&state.join("authority.json"))? {
        if present(&state.join("renewed"))? {
            return Err("missing existing authority".into());
        }
        for name in plan.keys() {
            let identity = root.join(name).join("identity");
            if present(&identity)? && present(&identity.join("ca.crt"))? {
                return Err("missing existing authority".into());
            }
        }
    }
    let authority = Authority::load(&state)?;
    for (name, audiences) in &plan {
        let volume = root.join(name);
        let tokens = volume.join("service-tokens");
        directory(&tokens, if name == "gateway" { 0o755 } else { 0o700 })?;
        remove_old_tokens(&tokens, audiences)?;
        if receiver(name) {
            let identity = volume.join("identity");
            directory(&identity, 0o700)?;
            replace(&identity.join("namespace"), NAMESPACE, 0o600)?;
            replace(&identity.join("gateway"), GATEWAY, 0o600)?;
            replace(&identity.join("ca.crt"), &authority.ca, 0o600)?;
        }
    }
    let publisher = Publisher {
        _lock: lock,
        plan,
        authority,
    };
    publisher.renew(root, at)?;
    Ok(publisher)
}

impl Publisher {
    fn renew(&self, root: &Path, at: u64) -> Result<()> {
        for (name, audiences) in &self.plan {
            let volume = root.join(name);
            let subject = if name == "gateway" {
                format!("{GATEWAY}compose")
            } else {
                let service = name.strip_suffix("-jobs").unwrap_or(name);
                format!("system:serviceaccount:{NAMESPACE}:{service}")
            };
            if receiver(name) {
                replace(
                    &volume.join("identity/token"),
                    self.authority.sign(&subject, ISSUER, at)?,
                    0o600,
                )?;
            }
            for audience in audiences {
                replace(
                    &volume.join("service-tokens").join(audience),
                    self.authority.sign(&subject, audience, at)?,
                    if name == "gateway" { 0o644 } else { 0o600 },
                )?;
            }
        }
        replace(&root.join("state/renewed"), at.to_string(), 0o600)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (check, root, address) = match args.as_slice() {
        [root, address] => (false, Path::new(root), address),
        [command, root, address] if command == "check" => (true, Path::new(root), address),
        _ => return Err("usage: compose-identity [check] ROOT LISTEN".into()),
    };
    let address: SocketAddr = address.to_str().ok_or("invalid address")?.parse()?;
    let result = if check {
        server::check(root, address).await
    } else {
        server::serve(root, address).await
    };
    result.map_err(|_| "compose identity unavailable".into())
}
