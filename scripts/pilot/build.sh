set -euo pipefail
lane=${1:?expected seed, cold or warm}
[[ $lane == seed || $lane == cold || $lane == warm ]]
[[ ${J:?} == /* && $(uname -m) == x86_64 ]]
mkdir -p "$J"
cache=$J/dependency-cache
mkdir "$J/stubs"
(cd backend && sh skeleton.sh "$J/stubs")

{
  sed '/^FROM toolchain AS skeleton/,$d' backend/Dockerfile
  echo 'FROM toolchain AS deps'
  echo 'COPY --from=stubs / ./'
  grep '^RUN cargo auditable build .*--workspace' backend/Dockerfile
  if [[ $lane != seed ]]; then
    echo 'FROM deps AS build'
    sed '1,/^RUN cargo auditable build .*--workspace/d' backend/Dockerfile
  fi
} > "$J/Dockerfile"

builder=pilot-396-$lane
engine=moby/buildkit:v0.30.0@sha256:0168606be2315b7c807a03b3d8aa79beefdb31c98740cebdffdfeebf31190c9f
docker buildx create --name "$builder" --driver docker-container --driver-opt "image=$engine"
trap 'docker buildx rm "$builder"' EXIT
docker buildx inspect "$builder" --bootstrap
build=(docker buildx build --builder "$builder" --platform linux/amd64 --pull --progress=plain
       --file "$J/Dockerfile" --build-context "stubs=$J/stubs")
if [[ $lane == seed ]]; then
  "${build[@]}" --target deps --output type=cacheonly --cache-to "type=local,mode=min,dest=$cache" "$J/stubs"
  exit 0
fi

services=$(python3 scripts/verify/service_images.py built)
[[ -n $services ]]
reuse=()
if [[ $lane == warm ]]; then
  reuse+=(--cache-from "type=local,src=$cache")
fi
for service in $services; do
  "${build[@]}" "${reuse[@]}" --load --build-arg "SERVICE=$service" --tag "jaypay/$service" backend 2>&1 | tee "$J/$service.log"
  reuse=()
done
docker buildx rm "$builder"
trap - EXIT

first=$J/${services%% *}.log
awk -v lane="$lane" '
  /\[deps [0-9]+\/[0-9]+\] RUN cargo auditable build/ { deps=$1 }
  /\[build [0-9]+\/[0-9]+\] RUN find libs services/ { real=$1 }
  $1 == deps && $2 == "CACHED" { hit=1 }
  $1 == deps && $2 == "DONE" { built=1 }
  $1 == real && /Compiling / { compiled=1 }
  END {
    if (!deps || !compiled || (lane == "warm" ? !hit : hit || !built)) exit 1
    print lane, "dependency hit:", hit+0, "workspace compiled:", compiled
  }
' "$first"
make images SERVICES=

for service in $services; do
  image=jaypay/$service
  echo "$image"
  docker image inspect --format '{{.Os}}/{{.Architecture}} {{json .Config}}' "$image"
  container=$(docker create "$image")
  docker cp "$container:/service" - | tar -xO | sha256sum
  docker rm "$container" >/dev/null
done | sha256sum | cut -d' ' -f1 > "$J/equivalence"
