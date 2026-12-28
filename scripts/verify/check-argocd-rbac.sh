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
[ -f /workloads/service/money-service.yaml ] || exit 1
for environment in dev prod; do
  if [ "$environment" = prod ]; then
    policy=/example/prod/argocd-rbac-cm.yaml
    other=dev
  else
    other=prod
  fi
  rbac validate
  app=$environment/$environment-money-service
  for group in example:money-readers example:operators example:administrators example:unmapped; do
    case "$environment:$group" in
      *:example:operators|*:example:administrators|dev:example:money-readers) expected=Yes ;;
      *) expected=No ;;
    esac
    check "$expected" "$group" get applications "$app"
    check No "$group" get applications "$other/$other-money-service"
    for action in sync override create update delete action/apps/Deployment/restart; do
      check No "$group" "$action" applications "$app"
    done
    check No "$group" get applications "$environment/$environment-money-query-service"
    check No "$group" get logs "$app"
    check No "$group" create exec "$app"
    check No "$group" get projects "$environment"
    check No "$group" update projects "$environment"
    check No "$group" create applicationsets "$environment/$environment"
  done
  reader=example:operators
  if [ "$environment" = dev ]; then reader=example:money-readers; fi
  for file in /workloads/*/*.yaml; do
    name=${file##*/}
    sibling=$environment/$environment-${name%.yaml}
    [ "$sibling" = "$app" ] || check No "$reader" get applications "$sibling"
  done
  echo "argocd-rbac: $environment role checks passed"
done
