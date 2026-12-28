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
                    literal("PGSSLROOTCERT", CA), secret(COPY)]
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
