import glob
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SCRIPTS = os.path.dirname(os.path.abspath(__file__))
REALM_DIR = os.path.join(SCRIPTS, "..", "..", "infra", "docker", "keycloak", "import")
PLACEHOLDER = re.compile(r"\$\{([A-Z][A-Z0-9_]*)\}")


def imported(text, values):
    return json.loads(PLACEHOLDER.sub(lambda match: values[match.group(1)], text))


class FakeKeycloak:
    def __init__(self, token):
        self.token = token
        self.realms = {}

    def load(self, values):
        for path in sorted(glob.glob(os.path.join(REALM_DIR, "*.json"))):
            with open(path, encoding="utf-8") as handle:
                realm = imported(handle.read(), values)
            clients = realm.pop("clients", []) + [{"clientId": "account", "name": "${client_account}"}]
            users = [{**user, "username": user["username"].lower()} for user in realm.pop("users", [])]
            self.realms[realm["realm"]] = {"realm": realm, "clients": clients, "users": users}

    def answer(self, path, query, authorization):
        if authorization != f"Bearer {self.token}":
            return 401, {}
        parts = path.strip("/").split("/")
        if parts[:2] != ["admin", "realms"] or len(parts) < 3 or parts[2] not in self.realms:
            return 404, {}
        realm = self.realms[parts[2]]
        rest = parts[3:]
        if not rest:
            return 200, realm["realm"]
        if rest == ["clients"]:
            return 200, realm["clients"]
        if rest == ["identity-provider", "instances"]:
            return 200, realm["realm"].get("identityProviders", [])
        if rest == ["users"]:
            wanted = query.get("username", [""])[0].lower()
            return 200, [user for user in realm["users"] if user["username"] == wanted]
        return 404, {}


class RealmCheckTest(unittest.TestCase):
    def setUp(self):
        self.token = secrets.token_urlsafe(24)
        self.values = {name: secrets.token_hex(12) for name in self.placeholder_names()}
        self.keycloak = FakeKeycloak(self.token)
        self.keycloak.load(self.values)
        keycloak = self.keycloak

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                url = urllib.parse.urlsplit(self.path)
                status, body = keycloak.answer(url.path, urllib.parse.parse_qs(url.query), self.headers.get("Authorization"))
                payload = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.work = tempfile.mkdtemp()
        self.token_file = os.path.join(self.work, "token")
        with open(self.token_file, "w", encoding="utf-8") as handle:
            handle.write(self.token + "\n")

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        shutil.rmtree(self.work)

    @staticmethod
    def placeholder_names():
        names = set()
        for path in glob.glob(os.path.join(REALM_DIR, "*.json")):
            with open(path, encoding="utf-8") as handle:
                names.update(PLACEHOLDER.findall(handle.read()))
        return names

    def run_check(self, realm_dir=REALM_DIR):
        url = f"http://127.0.0.1:{self.server.server_address[1]}"
        return subprocess.run([sys.executable, os.path.join(SCRIPTS, "realm_check.py"), url, self.token_file, realm_dir],
                              capture_output=True, text=True, timeout=60)

    def client(self, realm, client_id):
        return next(client for client in self.keycloak.realms[realm]["clients"] if client["clientId"] == client_id)

    def test_passes_when_the_running_realms_hold_their_files(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("3 realms hold the settings of their files", result.stdout)

    def test_reports_a_realm_setting_that_differs_from_the_file(self):
        self.keycloak.realms["customer"]["realm"]["accessTokenLifespan"] = 300
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("customer.json, realm customer: accessTokenLifespan is 300 in Keycloak and 120 in the file", result.stdout)

    def test_reports_a_client_setting_that_differs_from_the_file(self):
        self.client("customer", "admin-cli")["directAccessGrantsEnabled"] = True
        self.client("staff", "jaypay-admin-console")["redirectUris"] = ["/callback", "/old"]
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("client admin-cli: directAccessGrantsEnabled is true in Keycloak and false in the file", result.stdout)
        self.assertIn("client jaypay-admin-console: redirectUris is [\"/callback\", \"/old\"] in Keycloak and [\"/callback\"] in the file", result.stdout)

    def test_reports_a_client_that_is_missing(self):
        clients = self.keycloak.realms["partner"]["clients"]
        clients.remove(self.client("partner", "partner-site"))
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("partner.json, realm partner: the client partner-site is missing in Keycloak", result.stdout)

    def test_reports_a_placeholder_that_reached_keycloak_as_text(self):
        self.client("partner", "partner-site")["rootUrl"] = "${PARTNER_SITE_URL}"
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("partner.json, realm partner: Keycloak holds the placeholder ${PARTNER_SITE_URL} as text", result.stdout)

    def test_reports_a_staff_account_named_by_its_placeholder(self):
        self.keycloak.realms["staff"]["users"][0]["username"] = "${staff_admin_username}"
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("staff.json, realm staff: Keycloak holds the placeholder ${STAFF_ADMIN_USERNAME} as text", result.stdout)


if __name__ == "__main__":
    unittest.main()
