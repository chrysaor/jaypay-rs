#!/bin/sh
set -eu

export VAULT_ADDR=http://127.0.0.1:8200
mount=kv-v1/data/encrypt
policy=membership-service

write() {
  for _ in $(seq 1 60); do
    vault status >/dev/null 2>&1 && break
    sleep 1
  done
  vault secrets list | grep -q "^$mount/ " || vault secrets enable -path="$mount" -version=2 kv >/dev/null
  vault kv put -mount="$mount" dbkey key="$ENCRYPTION_KEY" >/dev/null
  printf 'path "%s/data/dbkey" {\n  capabilities = ["read"]\n}\n' "$mount" | vault policy write "$policy" - >/dev/null
  vault auth tune -max-lease-ttl=87600h token/ >/dev/null
  for _ in $(seq 1 30); do
    vault token lookup "$VAULT_MEMBERSHIP_TOKEN" >/dev/null 2>&1 && return 0
    vault token create -id="$VAULT_MEMBERSHIP_TOKEN" -policy="$policy" -no-default-policy -orphan -ttl=87600h >/dev/null 2>&1 || true
    sleep 1
  done
  vault token lookup "$VAULT_MEMBERSHIP_TOKEN" >/dev/null 2>&1 || {
    echo "vault did not keep the token of membership-service" >&2
    exit 1
  }
}

check() {
  vault kv get -mount="$mount" -field=key dbkey >/dev/null &&
    [ "$(vault token capabilities "$VAULT_MEMBERSHIP_TOKEN" "$mount/data/dbkey")" = read ]
}

case "${1:-}" in
  write) write ;;
  check) check ;;
  *) echo "usage: $0 write|check" >&2; exit 2 ;;
esac
