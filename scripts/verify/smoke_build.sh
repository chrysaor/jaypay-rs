set -euo pipefail
dir=${SMOKE_DIR:?}
[[ $dir == /* && $(uname -m) == x86_64 ]]
builder=smoke-${GITHUB_RUN_ID:?}
engine=moby/buildkit:v0.30.0@sha256:0168606be2315b7c807a03b3d8aa79beefdb31c98740cebdffdfeebf31190c9f
build=(docker buildx build --builder "$builder" --platform linux/amd64 --progress=plain
       --file "$dir/Dockerfile" --build-context "stubs=$dir/stubs")

prepare() {
  mkdir -p "$dir"
  mkdir "$dir/stubs"
  (cd backend && sh skeleton.sh "$dir/stubs")
  image=$(awk 'NR == 1 && $3 == "AS" && $4 == "toolchain" {print $2}' backend/Dockerfile)
  [[ $image =~ ^rust:.+@sha256:[a-f0-9]{64}$ ]]
  grep -Fxq 'RUN apk add --no-cache bash g++ make' backend/Dockerfile
  docker run --rm --platform linux/amd64 "$image" sh -ec \
    'apk add --no-cache bash g++ make >/dev/null && apk info -v' | LC_ALL=C sort > "$dir/packages"
  test -s "$dir/packages"
  {
    sed '/^FROM toolchain AS skeleton/,$d' backend/Dockerfile
    echo 'RUN apk info -v | LC_ALL=C sort > /smoke-packages && test -s /smoke-packages'
    echo 'FROM toolchain AS deps'
    echo 'COPY --from=stubs / ./'
    grep '^RUN cargo auditable build .*--workspace' backend/Dockerfile
    echo 'FROM deps AS build'
    sed '1,/^RUN cargo auditable build .*--workspace/d' backend/Dockerfile
  } > "$dir/Dockerfile"
}

start_builder() {
  docker buildx create --name "$builder" --driver docker-container --driver-opt "image=$engine"
  docker buildx inspect "$builder" --bootstrap
}

dependencies() {
  "${build[@]}" --target deps --output type=cacheonly "$@" "$dir/stubs" 2>&1 | tee "$dir/deps.log"
}

dependency_hit() {
  awk '/\[deps [0-9]+\/[0-9]+\] RUN cargo auditable build/ { step=$1 }
       step && $1 == step && $2 == "CACHED" { hit=1 }
       END { exit !hit }' "$1"
}

build_images() {
  start_builder
  cold=true
  if [[ -d $dir/import ]]; then
    if dependencies --cache-from "type=local,src=$dir/import"; then
      if dependency_hit "$dir/deps.log"; then
        cold=false
      else
        echo "Smoke cache: transferred without a dependency hit"
      fi
    else
      grep -Eq '(failed to import cache|error importing cache)' "$dir/deps.log"
      if grep -Eq '\] RUN (cargo |rustup |apk )' "$dir/deps.log"; then exit 1; fi
      echo "Smoke cache: import failed before compilation, starting a fresh builder"
      docker buildx rm "$builder"
      start_builder
    fi
  fi
  services=$(python3 scripts/verify/service_images.py built)
  [[ -n $services ]]
  for service in $services; do
    "${build[@]}" --pull --load --build-arg "SERVICE=$service" --tag "jaypay/$service" backend \
      2>&1 | tee "$dir/$service.log"
  done
  first="$dir/${services%% *}.log"
  if [[ $cold == false ]] && ! dependency_hit "$first"; then
    echo "Smoke cache: no dependency hit in the real build"
    cold=true
  fi
  awk '/\[build [0-9]+\/[0-9]+\] RUN find libs services/ { step=$1 }
       step && $1 == step && /Compiling / { compiled=1 }
       END { exit !compiled }' "$first"
  make images SERVICES=
  echo "Smoke cache: cold=$cold, workspace compiled"
  echo "cold=$cold" >> "$GITHUB_OUTPUT"
}

case "${1:?}" in
  prepare) prepare ;;
  build) build_images ;;
  export)
    dependencies --cache-to "type=local,mode=min,dest=$dir/export"
    dependency_hit "$dir/deps.log" ;;
  cleanup) docker buildx rm "$builder" ;;
  *) exit 2 ;;
esac
