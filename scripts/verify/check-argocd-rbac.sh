#!/bin/sh
set -eu

policy=/example/argocd-rbac-cm.yaml
rbac() {
  argocd admin settings rbac "$@" --server http://127.0.0.1 --policy-file "$policy"
}

check() {
  expected=$1
  shift
  status=0
  answer=$(rbac can "$@") || status=$?
  case "$expected:$answer:$status" in
    Yes:Yes:0|No:No:1) ;;
    *) echo "argocd-rbac: expected $expected for $*, got $answer (exit $status)" >&2; exit 1 ;;
  esac
}

version=$(argocd version --client --short)
[ "$version" = "argocd: $1" ] || { echo "argocd-rbac: expected $1, got $version" >&2; exit 1; }
rbac validate
group=example:money-readers
app=dev/dev-money-service
check Yes "$group" get applications "$app"
for action in sync override create update delete action/apps/Deployment/restart; do
  check No "$group" "$action" applications "$app"
done
check No "$group" get logs "$app"
check No "$group" create exec "$app"
[ -f /workloads/service/money-service.yaml ] || exit 1
for file in /workloads/*/*.yaml; do
  name=${file##*/}
  other=dev/dev-${name%.yaml}
  [ "$other" = "$app" ] || check No "$group" get applications "$other"
done
check No "$group" get applications prod/prod-money-service
check No "$group" get projects dev
check No "$group" create applicationsets dev/dev
check No example:unmapped get applications "$app"
echo "argocd-rbac: only the expected application read passed"
