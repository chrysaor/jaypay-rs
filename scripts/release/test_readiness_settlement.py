from copy import deepcopy
import unittest

import readiness_settlement


CA = "/etc/jaypay/authority/authority.pem"
COPY = "SETTLEMENT_COPY_PASSWORD"


def secret(name):
    return {"name": name, "valueFrom": {"secretKeyRef": {"name": "jaypay", "key": name}}}


def literal(name, value):
    return {"name": name, "value": value}


class SettlementInputsTest(unittest.TestCase):
    def setUp(self):
        self.job = [literal("PGHOST", "db.example.org"), literal("PGSSLMODE", "verify-full"),
                    literal("PGSSLROOTCERT", CA), secret(COPY), literal("PGUSER", "admin"),
                    secret("PGPASSWORD"), secret("WALLET_DATABASE_PASSWORD"), secret("MONEY_DATABASE_PASSWORD"),
                    secret("MONEY_MIGRATOR_PASSWORD")]
        self.reader = [literal("SETTLEMENT_POSTGRES_ADDRESS", "db.example.org:5432"), secret(COPY),
                       secret("SETTLEMENT_READ_MODEL_PASSWORD")]

    def check(self):
        readiness_settlement.check_connections(self.job, self.reader)

    def test_default_and_explicit_ports(self):
        self.check()
        self.job.append(literal("PGPORT", "5433"))
        with self.assertRaises(ValueError):
            self.check()
        self.reader[0]["value"] = "db.example.org:5433"
        self.check()

    def test_alternate_destination_or_tls_downgrade(self):
        for item in [literal("PGHOSTADDR", "127.0.0.1"), literal("PGSERVICE", "other"),
                     literal("PGHOST", "db.example.org"), secret("PGPORT")]:
            with self.subTest(item=item["name"]), self.assertRaises(ValueError):
                readiness_settlement.check_connections(self.job + [item], self.reader)
        for i, value in enumerate(("other.example.org", "require", "/other")):
            job = deepcopy(self.job)
            job[i]["value"] = value
            with self.assertRaises(ValueError):
                readiness_settlement.check_connections(job, self.reader)

    def test_duplicate_or_misdirected_secret(self):
        with self.assertRaises(ValueError):
            readiness_settlement.check_connections(self.job, self.reader + [secret("SETTLEMENT_POSTGRES_ADDRESS")])
        for change in ({"key": "other"}, {"name": "other"}, {"optional": True}):
            reader = deepcopy(self.reader)
            reader[1]["valueFrom"]["secretKeyRef"].update(change)
            with self.assertRaises(ValueError):
                readiness_settlement.check_connections(self.job, reader)

    def test_local_fallback_and_expansion(self):
        for host in ("postgres", "$(OTHER)", "a.b,c.d", "127.0.0.1"):
            self.job[0]["value"] = host
            self.reader[0]["value"] = host + ":5432"
            with self.assertRaises(ValueError):
                self.check()

    def test_provisioning_needs_distinct_required_references(self):
        for item in self.job[5:]:
            with self.subTest(key=item["name"]), self.assertRaises(ValueError):
                readiness_settlement.check_connections([entry for entry in self.job if entry != item], self.reader)
        for change in ({"key": COPY}, {"key": "SETTLEMENT_READ_MODEL_PASSWORD"}, {"optional": True}):
            job = deepcopy(self.job)
            job[5]["valueFrom"]["secretKeyRef"].update(change)
            with self.assertRaises(ValueError):
                readiness_settlement.check_connections(job, self.reader)
        self.job[5] = literal("PGPASSWORD", "")
        with self.assertRaises(ValueError):
            self.check()


class SettlementBundleTest(unittest.TestCase):
    def setUp(self):
        self.name = "settlement-clickhouse-tls-revision"
        mounts = [{"name": "files", "readOnly": True, "mountPath": CA, "subPath": "authority.pem"}]
        for kind in ("config", "users"):
            mounts.append({"name": "files", "readOnly": True, "subPath": kind + ".xml",
                           "mountPath": f"/etc/clickhouse-server/{kind}.d/settlement.xml"})
        self.pod = {"containers": [{"volumeMounts": mounts}],
                    "volumes": [{"name": "files", "configMap": {"name": self.name}}]}
        options = ('<addresses_expr from_env="SETTLEMENT_POSTGRES_ADDRESS" overridable="false"/>'
                   '<sslmode overridable="false">verify-full</sslmode>'
                   f'<sslrootcert overridable="false">{CA}</sslrootcert>')
        collections = "".join(f"<settlement_{db}>{options}</settlement_{db}>" for db in ("money", "payment"))
        self.xml = f"<clickhouse><named_collections>{collections}</named_collections></clickhouse>"
        self.data = {"authority.pem": "bundle", "config.xml": self.xml, "users.xml": "<clickhouse/>"}
        self.maps = {self.name: {"immutable": True, "data": self.data}}

    def check(self):
        readiness_settlement.check_bundle(self.pod, self.maps, "bundle")

    def test_each_collection_requires_the_pinned_address_and_ca(self):
        self.check()
        for old, new in (("verify-full", "prefer"), (CA, "/tmp/other"),
                         ("SETTLEMENT_POSTGRES_ADDRESS", "OTHER"), ("false", "true")):
            self.data["config.xml"] = self.xml.replace(old, new, 1)
            with self.subTest(option=old), self.assertRaises(ValueError):
                self.check()

    def test_rotation_cannot_mix_files(self):
        self.data["authority.pem"] = "other"
        with self.assertRaises(ValueError):
            self.check()
        self.data["authority.pem"] = "bundle"
        self.pod["volumes"][0]["configMap"]["optional"] = True
        with self.assertRaises(ValueError):
            self.check()
