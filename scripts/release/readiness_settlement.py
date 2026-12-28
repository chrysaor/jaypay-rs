import re
from xml.etree import ElementTree

from dev_identity import require


CA = "/etc/jaypay/authority/authority.pem"
COPY = "SETTLEMENT_COPY_PASSWORD"
READER = "settlement-clickhouse"


def environment(items):
    entries = {item["name"]: item for item in items}
    require(len(entries) == len(items), READER, "duplicate environment sources")
    return entries


def reference(entries, key):
    ref = entries.get(key, {}).get("valueFrom", {}).get("secretKeyRef", {})
    require(ref.get("name") and ref.get("key") and not ref.get("optional"), READER, "required Secret references")
    return ref["name"], ref["key"]


def check_connections(job, reader):
    db, ch = environment(job), environment(reader)
    permitted = {"PGHOST", "PGPORT", "PGUSER", "PGPASSWORD", "PGSSLMODE", "PGSSLROOTCERT"}
    require(all(not key.startswith("PG") or key in permitted for key in db), READER, "database overrides")
    host = db.get("PGHOST", {}).get("value", "")
    port = db.get("PGPORT", {"value": "5432"}).get("value", "")
    require(re.fullmatch(r"[a-z0-9.-]+", host) and "." in host and not re.fullmatch(r"[0-9.]+", host)
            and re.fullmatch(r"[1-9][0-9]{0,4}", port) and int(port) <= 65535
            and ch.get("SETTLEMENT_POSTGRES_ADDRESS", {}).get("value") == f"{host}:{port}",
            READER, "external database host and port")
    require(db.get("PGSSLMODE", {}).get("value") == "verify-full"
            and db.get("PGSSLROOTCERT", {}).get("value") == CA, READER, "database TLS settings")
    require(db.get("PGUSER", {}).get("value") and reference(db, COPY) == reference(ch, COPY),
            READER, "database administrator and shared copy credential")
    keys = ("PGPASSWORD", COPY, "WALLET_DATABASE_PASSWORD", "MONEY_DATABASE_PASSWORD", "MONEY_MIGRATOR_PASSWORD")
    refs = {reference(db, key) for key in keys}
    require(len(refs) == len(keys) and reference(ch, "SETTLEMENT_READ_MODEL_PASSWORD") not in refs,
            READER, "distinct provisioning and report credentials")


def mounted_config(pod, mount, path, key=None):
    container, = pod["containers"]
    entry, = [item for item in container["volumeMounts"] if item["mountPath"] == path]
    volume, = [item for item in pod["volumes"] if item["name"] == mount]
    source = volume["configMap"]
    require(entry["name"] == mount and entry.get("readOnly") and entry.get("subPath") == key
            and not source.get("optional") and "items" not in source, READER, "required read-only configuration")
    return source["name"]


def check_bundle(pod, maps, authority):
    name = mounted_config(pod, "files", CA, "authority.pem")
    bundle = maps[name]
    data = bundle["data"]
    require(name.startswith("settlement-clickhouse-tls-") and bundle.get("immutable")
            and authority and data["authority.pem"] == authority, READER, "immutable database CA")
    for kind in ("config", "users"):
        path = f"/etc/clickhouse-server/{kind}.d/settlement.xml"
        require(mounted_config(pod, "files", path, kind + ".xml") == name and data[kind + ".xml"],
                READER, "revision-specific files")
    xml = ElementTree.fromstring(data["config.xml"])
    for db in ("payment", "money"):
        collection, = xml.findall("named_collections/settlement_" + db)
        address, = collection.findall("addresses_expr")
        require(address.attrib == {"from_env": "SETTLEMENT_POSTGRES_ADDRESS", "overridable": "false"},
                READER, "fixed database address")
        for key, value in (("sslmode", "verify-full"), ("sslrootcert", CA)):
            option, = collection.findall(key)
            require(option.text == value and option.get("overridable") == "false", READER, "verified TLS")


def check_settlement(objects):
    try:
        maps = {item["metadata"]["name"]: item for item in objects if item["kind"] == "ConfigMap"}
        job, = [item for item in objects if item["kind"] == "Job"]
        reader, = [item for item in objects if item["kind"] == "StatefulSet"]
        require(reader["metadata"]["name"] == READER and job["metadata"]["name"].startswith("databases-"),
                READER, "expected workloads")
        db, ch = (obj["spec"]["template"]["spec"] for obj in (job, reader))
        ca = mounted_config(db, "authority", "/etc/jaypay/authority")
        check_bundle(ch, maps, maps[ca]["data"]["authority.pem"])
        check_connections(db["containers"][0]["env"], ch["containers"][0]["env"])
    except (AttributeError, KeyError, IndexError, TypeError, ElementTree.ParseError):
        raise ValueError("Dev settlement: check the rendered Job, TLS bundle and credentials") from None
