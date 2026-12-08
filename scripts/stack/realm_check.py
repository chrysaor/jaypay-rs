#!/usr/bin/env python3
import glob
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

PLACEHOLDER = re.compile(r"\$\{[A-Z][A-Z0-9_]*\}")
COMPARED_LISTS = ("redirectUris", "webOrigins")
NOT_COMPARED = {"secret"}


def compared(value):
    if isinstance(value, (bool, int, float, str)):
        return "${" not in str(value)
    if isinstance(value, list):
        return all(isinstance(item, str) and "${" not in item for item in value)
    return False


def differences(where, wanted, running, lists):
    problems = []
    for key, value in sorted(wanted.items()):
        if key in NOT_COMPARED or not compared(value) or (isinstance(value, list) and key not in lists):
            continue
        actual = running.get(key)
        if isinstance(value, list):
            value, actual = sorted(value), sorted(actual or [])
        if actual != value:
            problems.append(f"{where}: {key} is {json.dumps(actual)} in Keycloak and {json.dumps(value)} in the file")
    return problems


def check(get, path):
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
    wanted = json.loads(text)
    realm = wanted["realm"]
    where = f"{os.path.basename(path)}, realm {realm}"
    running = get(f"/admin/realms/{urllib.parse.quote(realm)}")
    clients = get(f"/admin/realms/{urllib.parse.quote(realm)}/clients")
    providers = get(f"/admin/realms/{urllib.parse.quote(realm)}/identity-provider/instances")
    users = []
    for user in wanted.get("users", []):
        if "${" in user.get("username", ""):
            users += get(f"/admin/realms/{urllib.parse.quote(realm)}/users?exact=true&briefRepresentation=true&username={urllib.parse.quote(user['username'])}")

    seen = json.dumps([running, clients, providers, users]).lower()
    problems = [f"{where}: Keycloak holds the placeholder {name} as text" for name in sorted(set(PLACEHOLDER.findall(text))) if name.lower() in seen]

    problems += differences(where, wanted, running, ())
    by_id = {client["clientId"]: client for client in clients}
    for client in wanted.get("clients", []):
        client_id = client["clientId"]
        if "${" in client_id:
            continue
        if client_id not in by_id:
            problems.append(f"{where}: the client {client_id} is missing in Keycloak")
            continue
        problems += differences(f"{where}, client {client_id}", client, by_id[client_id], COMPARED_LISTS)
    return problems


def main():
    keycloak, token_file, realm_dir = sys.argv[1:4]
    with open(token_file, encoding="utf-8") as handle:
        token = handle.read().strip()

    def get(path):
        request = urllib.request.Request(keycloak.rstrip("/") + path, headers={"Authorization": f"Bearer {token}"})
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                return json.load(response)
        except urllib.error.HTTPError as error:
            sys.exit(f"realm-check: GET {path} answered HTTP {error.code}")

    files = sorted(glob.glob(os.path.join(realm_dir, "*.json")))
    if not files:
        sys.exit(f"realm-check: no realm file in {realm_dir}")
    problems = [problem for path in files for problem in check(get, path)]
    for problem in problems:
        print(problem)
    if problems:
        sys.exit(f"realm-check: {len(problems)} difference(s) between the running realms and their files")
    print(f"realm-check: {len(files)} realms hold the settings of their files and no placeholder")


if __name__ == "__main__":
    main()
