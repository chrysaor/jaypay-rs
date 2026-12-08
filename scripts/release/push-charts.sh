#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

[ $# -ge 3 ] || { echo "usage: push-charts.sh <registry> <version> <chart directory>..." >&2; exit 2; }
registry=$1 version=$2
shift 2
grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?' <<<"$version" ||
  { echo "$version is no semantic version, and a chart is published under one" >&2; exit 2; }

helm_image=$(sed -n 's/^HELM_IMAGE=//p' scripts/verify/verify.sh)
packages=${CHART_PACKAGES:-$root/build/chart-packages}
sign_in=${DOCKER_CONFIG:-$HOME/.docker}/config.json
host=${registry%%/*}
mounts=(-v "$root:/repo" -v "$packages:/packages")
[ ! -f "$sign_in" ] || mounts+=(-v "$sign_in:/tmp/.docker/config.json:ro")
transport=()
case "${host%%:*}" in
  localhost | 127.0.0.1) transport=(--plain-http) ;;
esac

helm() {
  docker run --rm --network host --user "$(id -u):$(id -g)" -e HOME=/tmp "${mounts[@]}" -w /repo "$helm_image" "$@"
}

mkdir -p "$packages"
scripts/verify/pull-image.sh "$helm_image"
for chart in "$@"; do
  name=$(basename "$chart")
  helm package "$chart" --version "$version" --app-version "$version" --destination /packages
  [ -f "$packages/$name-$version.tgz" ] || { echo "helm packaged no $name-$version.tgz" >&2; exit 1; }
  helm push "/packages/$name-$version.tgz" "oci://$registry/jaypay-rs-charts" ${transport[@]+"${transport[@]}"}
  echo "$registry/jaypay-rs-charts/$name:$version is published"
done
