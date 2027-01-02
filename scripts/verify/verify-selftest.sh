#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$root/build"
work=$(mktemp -d "$root/build/verify-selftest.XXXXXX")
trap 'wait; rm -rf "$work"' EXIT
failures=0
later=0
at_once=${SELFTEST_AT_ONCE:-4}
share=${SELFTEST_SHARE:-1/1}
share_number=${share%/*}
share_count=${share#*/}
cases=0
ran=0
mkdir "$work/later"
export INSTALL_CACHE=$root/build/install

copy_repo() {
  local dest="$work/$1"
  mkdir -p "$dest"
  git -C "$root" ls-files -co --exclude-standard -- scripts Makefile README.md CHANGELOG.md CONTRIBUTING.md SECURITY.md image-exceptions.json zap-baseline.json docs backend deploy infra/terraform infra/docker frontend/Dockerfile frontend/site.conf.template frontend/apps frontend/package.json frontend/package-lock.json frontend/.npmrc frontend/npm-packages.json .github |
    while IFS= read -r path; do
      [ -e "$root/$path" ] || [ -L "$root/$path" ] || continue
      printf '%s\n' "$path"
    done |
    tar -C "$root" -cf - -T - |
    tar -C "$dest" -xf -
  echo "$dest"
}

in_share() {
  cases=$((cases + 1))
  [ $(((cases - 1) % share_count)) -eq $((share_number - 1)) ] || return 1
  ran=$((ran + 1))
}

expect() {
  in_share || return 0
  expect_now "$@"
}

expect_now() {
  local step=$1 want=$2 dir=$3 planted=${4:-}
  local out status=0
  out=$("$dir/scripts/verify/verify.sh" "$step" 2>&1) || status=$?
  if [ "$want" = pass ] && [ "$status" -eq 0 ]; then
    echo "ok   $step passes on a clean copy"
  elif [ "$want" = fail ] && [ "$status" -ne 0 ] && grep -q "^FAILED: $step$" <<<"$out" && grep -q "$planted" <<<"$out"; then
    echo "ok   $step fails on the planted $planted"
  else
    echo "FAIL $step (exit $status, wanted $want)"
    echo "$out" | tail -20
    failures=$((failures + 1))
  fi
}

expect_later() {
  in_share || return 0
  later=$((later + 1))
  while [ "$(jobs -rp | wc -l)" -ge "$at_once" ]; do sleep 1; done
  (failures=0; expect_now "$@"; [ "$failures" -eq 0 ]) >"$work/later/$(printf '%04d' "$later")" 2>&1 &
  pids[$later]=$!
}

settle() {
  local i
  for ((i = 1; i <= later; i++)); do
    wait "${pids[$i]}" || failures=$((failures + 1))
    cat "$work/later/$(printf '%04d' "$i")"
  done
}

expect_run() {
  local name=$1 want=$2 planted=$3 out status=0
  shift 3
  out=$("$@" 2>&1) || status=$?
  if { [ "$want" = pass ] && [ "$status" -eq 0 ]; } || { [ "$want" = fail ] && [ "$status" -ne 0 ]; }; then
    if grep -q -- "$planted" <<<"$out"; then
      echo "ok   $name $([ "$want" = pass ] && echo passes || echo fails)${planted:+ with $planted}"
      return
    fi
  fi
  echo "FAIL $name (exit $status, wanted $want)"
  echo "$out" | tail -20
  failures=$((failures + 1))
}

check_background_failure() {
  local work="$work/background" failures=0 cases=0 ran=0 later=0 share_number=1 share_count=1
  mkdir -p "$work/later" "$work/scripts/verify" || return 1
  printf '%s\n' '#!/usr/bin/env bash' 'echo "ok   earlier check"' 'exit 1' >"$work/scripts/verify/verify.sh" || return 1
  chmod +x "$work/scripts/verify/verify.sh" || return 1
  expect_later charts pass "$work"
  settle
  [ "$failures" -eq 1 ]
}

expect_run "a failed background check with an earlier success in its log" pass "^ok   earlier check" check_background_failure

changelog() {
  python3 "$root/scripts/verify/changelog.py" "$@"
}

steps_of() { sed -nE "s/$1/\\1/p" "$2" | tr ' ' '\n' | sort -u; }
expect_run "CI runs every step of verify.sh" pass "" diff <(steps_of '^ALL_STEPS=\((.*)\)$' "$root/scripts/verify/verify.sh") \
  <(cat "$root/.github/workflows/ci.yml" "$root/.github/workflows/security.yml" | steps_of '.*make verify STEPS="?([^"]*)"?$' /dev/stdin)

expect_run "CI tests every backend package in one part and runs the self-test for every file it reads" pass "" python3 "$root/scripts/verify/ci_workflow.py" "$root"

dir=$(copy_repo ci-knowledge)
perl -pi -e 's/^      - run: make knowledge$/      - run: make knowledge || true/' "$dir/.github/workflows/ci.yml"
expect_run "CI reports a failed knowledge check" fail "the knowledge job must run make knowledge" python3 "$root/scripts/verify/ci_workflow.py" "$dir"

dir=$(copy_repo ci-parts)
perl -pi -e 's/^(\s+exclude: payment-service) remittance-service/$1/' "$dir/.github/workflows/ci.yml"
expect_run "a backend package in a part of its own and in the last part" fail "remittance-service is tested in a part of its own and again in the part that excludes the others" python3 "$root/scripts/verify/ci_workflow.py" "$dir"

dir=$(copy_repo backend-shares)
echo 'fn main() {}' >"$dir/backend/services/money-service/tests/planted_binary.rs"
expect_run "a test binary of money-service without a measured time runs in one share and is named" pass "planted_binary has no measured time" \
  bash -c 'money_shares() { for k in 1 2 3 4; do python3 "$1" "$2" "$k/4" money-service | tr " " "\n"; done; }; money_shares "$@" 2>&1 >/dev/null; [ "$(money_shares "$@" 2>/dev/null | grep -cx planted_binary)" = 1 ]' _ "$root/scripts/verify/backend_shares.py" "$dir"
dir=$(copy_repo backend-timings)
perl -0pi -e 's/("money-service": \{\s*"([^"]+)": \d+,)/$1\n    "$2": 1,/' "$dir/scripts/verify/backend-timings.json"
expect_run "a test binary of money-service measured twice" fail "is measured twice in scripts/verify/backend-timings.json" python3 "$root/scripts/verify/backend_shares.py" "$dir" 1/4 money-service

compose_images() { cat "$root/infra/docker/compose.yaml" "$root/infra/docker/service-images.yaml" | sed -n 's/^ *image: jaypay\///p' | sort -u; }
scanned_images() { make -s --no-print-directory -C "$root" -n scan-images "$@" | tr ' ' '\n' | sed -n 's/^jaypay\///p' | sort -u; }
expect_run "make scan-images scans every jaypay image that compose.yaml runs" pass "" diff <(compose_images) <(scanned_images)
expect_run "make scan-images without the gateway" fail "< gateway" diff <(compose_images) <(scanned_images IMAGES="$(scanned_images | grep -vx gateway | tr '\n' ' ')")

clean=$(copy_repo clean)
expect changelog pass "$clean"
expect migrations pass "$clean"
expect docs pass "$clean"
expect actionlint pass "$clean"
expect english pass "$clean"
expect env pass "$clean"
expect scripts pass "$clean"
expect_later charts pass "$clean"

dir=$(copy_repo docs-events)
perl -pi -e 's/"x-service": "payment-service"/"x-service": "billing-service"/' "$dir/docs/events/asyncapi.json"
expect docs fail "$dir" "payment-service writes jaypay.flow.events and docs/events/asyncapi.json does not say so"

dir=$(copy_repo docs-diagram)
perl -pi -e 's/forwarded when the staff token carries the role/forwarded at once/' "$dir/docs/diagrams/request-path.svg"
expect docs fail "$dir" "request-path.svg differs from what scripts/verify/check-docs.py draws"

dir=$(copy_repo docs-partner)
perl -pi -e 's/partner test site, port 8094/partner test site/' "$dir/docs/diagrams/request-path.svg"
expect docs fail "$dir" "request-path.svg differs from what scripts/verify/check-docs.py draws"

dir=$(copy_repo docs-failure-path)
perl -pi -e 's{"/banking/info"}{"/banking/information"}' "$dir/backend/services/remittance-service/src/adapter/banking.rs"
expect docs fail "$dir" "remittance-service calls /banking/information, which the failure path table does not list"

dir=$(copy_repo docs-flow-step-reason)
perl -pi -e 's/The bank refused the payout to the merchant/The bank turned the payout down/' "$dir/backend/services/payment-service/src/adapter/flow.rs"
expect docs fail "$dir" 'a service publishes the reason "The bank turned the payout down", which the series table does not list'

dir=$(copy_repo docs-repeated-request)
perl -pi -e 's/=> "REFUND"/=> "REFUND_OF_A_DECREASE"/' "$dir/backend/services/money-service/src/application.rs"
expect docs fail "$dir" "money-service counts the repeats of REFUND_OF_A_DECREASE, which the repeat series table does not list"

dir=$(copy_repo docs-error-code)
perl -pi -e 's/"FLOW_NOT_FOUND"/"FLOW_IS_MISSING"/' "$dir/backend/services/event-flow-service/src/adapter/web.rs"
expect docs fail "$dir" "event-flow-service answers the code FLOW_IS_MISSING, which the page does not list"

dir=$(copy_repo docs-error-contract)
perl -pi -e 's/409 `ORDER_ID_REUSED`/409 `ORDER_ID_TAKEN`/' "$dir/docs/api-contract.md"
expect docs fail "$dir" "names the code ORDER_ID_TAKEN next to a status, which docs/errors.md does not list"

dir=$(copy_repo docs-alt)
perl -pi -e 's/ On port 8094 it serves the partner test site from frontend-partner and passes the sign-in of the realm partner to Keycloak\.//' "$dir/docs/system-reference.md"
expect docs fail "$dir" "docs/system-reference.md: the text of diagrams/request-path.svg differs from its description"

dir=$(copy_repo docs-view-gone)
rm "$dir/docs/architecture/risks.md"
expect docs fail "$dir" "docs/architecture/risks.md is missing"

dir=$(copy_repo docs-view-ninth)
printf '# Performance\n' >"$dir/docs/architecture/performance.md"
expect docs fail "$dir" "docs/architecture/performance.md is not one of the eight views or their index"

dir=$(copy_repo docs-view-section)
perl -pi -e 's/^## Target Architecture$/## Later/' "$dir/docs/architecture/devops.md"
expect docs fail "$dir" "docs/architecture/devops.md has the sections"

dir=$(copy_repo docs-view-translation)
rm "$dir/docs/architecture/ja/security.md"
expect docs fail "$dir" "docs/architecture/ja/security.md is missing"

dir=$(copy_repo docs-view-state)
perl -0pi -e 's/\| Planned \|/| Implemented |/' "$dir/docs/architecture/quality.md"
expect docs fail "$dir" "docs/architecture/ko/quality.md differs from docs/architecture/quality.md in the states of its assessment"

dir=$(copy_repo docs-overview)
perl -pi -e 's/a database for each of 8 services/a database for each of 9 services/' "$dir/docs/diagrams/overview.svg"
expect docs fail "$dir" "overview.svg differs from what scripts/verify/check-docs.py draws"

dir=$(copy_repo docs-overview-alt)
perl -pi -e 's/ and Grafana shows all three\.\]/.]/' "$dir/docs/system-reference.md"
expect docs fail "$dir" "docs/system-reference.md: the text of diagrams/overview.svg differs from its description"

dir=$(copy_repo stack-memory)
perl -pi -e 's/add up to 8,320 MiB/add up to 7,000 MiB/' "$dir/infra/docker/README.md"
expect docs fail "$dir" "infra/docker/README.md: says 38 containers and 7,000 MiB, compose.yaml has 38 containers and 8,320 MiB"

dir=$(copy_repo docs-call)
perl -0pi -e 's/(\n  banking-service:\n    http: \[)/$1money-query-service, /' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect docs fail "$dir" "money-query-service calls banking-service"

dir=$(copy_repo docs-port)
perl -pi -e 's/127\.0\.0\.1:8094:8094/127.0.0.1:8095:8094/' "$dir/infra/docker/compose.yaml"
expect docs fail "$dir" "gateway: Host port says"

dir=$(copy_repo docs-service-row)
perl -ni -e 'print unless /^\| \[wallet-service\]\(services\.md#wallet-service\)/' "$dir/docs/system-reference.md"
expect docs fail "$dir" "docs/system-reference.md: the Service table has no row wallet-service"

dir=$(copy_repo docs-memory)
perl -0pi -e 's/(\n  frontend-web:\n(?:    .*\n)*?    mem_limit:) 64m/$1 48m/' "$dir/infra/docker/compose.yaml"
expect docs fail "$dir" "frontend-web: Memory limit says"

dir=$(copy_repo docs-volume-row)
perl -ni -e 'print unless /^\| `local`, `dev`, `prod` \| `kafka` \| `data` \|/' "$dir/docs/cluster-state.md"
expect docs fail "$dir" "docs/cluster-state.md: no row for the volume data of kafka in dev"

dir=$(copy_repo docs-volume-new)
printf 'scratch:\n  - /tmp\n' >>"$dir/deploy/envs/platform/dependency/prometheus.yaml"
expect docs fail "$dir" "docs/cluster-state.md: no row for the volume scratch of prometheus in platform"

dir=$(copy_repo docs-volume-gone)
rm "$dir/deploy/envs/platform/dependency/grafana.yaml"
expect docs fail "$dir" "docs/cluster-state.md: the row of the volume data of grafana in platform names no volume"

dir=$(copy_repo docs-volume-empty-cell)
perl -pi -e 's/^(\| `platform` \| `prometheus` \| `data` \| .*\| )Nothing( \| \[#\d+\])/$1$2/' "$dir/docs/cluster-state.md"
expect docs fail "$dir" "the row of the volume data of prometheus in platform leaves Protected today by empty"

dir=$(copy_repo docs-volume-claim)
printf -- '---\napiVersion: v1\nkind: PersistentVolumeClaim\nmetadata:\n  name: planted\n' >>"$dir/deploy/charts/service/templates/service.yaml"
expect docs fail "$dir" "deploy/charts/service/templates/service.yaml claims a volume outside dependency.dataClaim"

dir=$(copy_repo docs-decisions-over-the-limit)
for number in $(seq 9001 $((9101 - $(find "$dir/docs/decisions" -maxdepth 1 -name '[0-9][0-9][0-9][0-9]-*.md' | wc -l)))); do
  echo "# $number. Planted" >"$dir/docs/decisions/$number-planted.md"
done
expect docs fail "$dir" "docs/decisions holds 101 records and may hold 100"

dir=$(copy_repo images-released)
perl -0pi -e 's/(\n  banking-service:\n    image: )\S+\n    pull_policy: never\n/$1ghcr.io\/chrysaor\/jaypay-rs-banking-service:v0.10.0\n    pull_policy: missing\n/' "$dir/infra/docker/service-images.yaml"
expect docs fail "$dir" "every entry must be"

dir=$(copy_repo images-built)
rm -rf "$dir/backend/services/money-query-service"
expect docs fail "$dir" "money-query-service is built in this repository"

dir=$(copy_repo conflict-markers)
marker() { printf "$1%.0s" 1 2 3 4 5 6 7; }
for sign in '<' '|' '>'; do
  printf '%s HEAD\n' "$(marker "$sign")" >"$dir/docs/planted-conflict.md"
  expect docs fail "$dir" "docs/planted-conflict.md:1: a conflict marker that a merge left"
done
printf 'A title\n=======\n' >"$dir/docs/planted-conflict.md"
expect docs pass "$dir"
rm "$dir/docs/planted-conflict.md"
printf 'fn main() {}\n%s main\n' "$(marker '>')" >"$dir/backend/planted_conflict.rs"
expect docs fail "$dir" "backend/planted_conflict.rs:2: a conflict marker that a merge left"

dir=$(copy_repo english)
printf '\xed\x95\x9c\xea\xb8\x80\n' >"$dir/docs/planted-hangul.md"
expect english fail "$dir" planted-hangul.md

dir=$(copy_repo english-korean-view)
expect english pass "$dir" ""

dir=$(copy_repo english-japanese-view)
printf '\xed\x95\x9c\xea\xb8\x80\n' >>"$dir/docs/architecture/ja/system.md"
expect english fail "$dir" "docs/architecture/ja/system.md"

dir=$(copy_repo english-agent)
mkdir -p "$dir/agent/docs/guides"
printf '\xed\x95\x9c\xea\xb8\x80\n' >"$dir/agent/docs/guides/example.ko.md"
expect english pass "$dir" ""
cp "$dir/agent/docs/guides/example.ko.md" "$dir/agent/docs/guides/example.ko.rs"
expect english fail "$dir" "agent/docs/guides/example.ko.rs"
mv "$dir/agent/docs/guides/example.ko.rs" "$dir/agent/docs/guides/example.ja.md"
expect english fail "$dir" "agent/docs/guides/example.ja.md"

mv "$dir/agent/docs/guides/example.ja.md" "$dir/agent/example.ko.md"
expect english fail "$dir" "agent/example.ko.md"

dir=$(copy_repo english-jamo)
printf '\xe3\x85\x8e\xe3\x85\x8f\n' >"$dir/docs/planted-jamo.md"
expect english fail "$dir" planted-jamo.md

dir=$(copy_repo english-nul)
printf 'text\0\xed\x95\x9c\xea\xb8\x80\n' >"$dir/docs/planted-nul.md"
expect english fail "$dir" planted-nul.md

plant_releases() {
  printf '\n## [0.2.0] - 2001-02-01\n\n### Added\n\n- Planted second release ([#2](https://github.com/chrysaor/jaypay-rs/pull/2))\n\n## [0.1.0] - 2001-01-01\n\n### Added\n\n- Planted first release ([#1](https://github.com/chrysaor/jaypay-rs/pull/1))\n' >>"$1/CHANGELOG.md"
}

dir=$(copy_repo changelog-releases)
plant_releases "$dir"
expect changelog pass "$dir"

dir=$(copy_repo changelog-order)
plant_releases "$dir"
perl -pi -e 's/^## \[0\.2\.0\]/## [0.0.9]/' "$dir/CHANGELOG.md"
expect changelog fail "$dir" "\[0.0.9\] must be newer than \[0.1.0\]"

dir=$(copy_repo changelog-heading)
plant_releases "$dir"
perl -pi -e 's/^## \[0\.1\.0\] - (\d+)-(\d+)-(\d+)$/## [0.1.0] - $3.$2.$1/' "$dir/CHANGELOG.md"
expect changelog fail "$dir" "is not a version heading"

dir=$(copy_repo changelog-empty-group)
plant_releases "$dir"
perl -pi -e 's/^(## \[0\.1\.0\])/### Fixed\n\n$1/' "$dir/CHANGELOG.md"
expect changelog fail "$dir" "### Fixed has no entries in \[0.2.0\]"

dir=$(copy_repo changelog-link)
plant_releases "$dir"
perl -0pi -e 's/ \(\[#\d+\]\([^)]*\)\)$//m' "$dir/CHANGELOG.md"
expect changelog fail "$dir" "does not end with a PR or issue link"

plant_unreleased_entry() {
  perl -0pi -e 's/(## \[Unreleased\]\n\n### \w+\n\n)/$1- Planted release entry ([#1](https:\/\/github.com\/chrysaor\/jaypay-rs\/pull\/1))\n/ or s/(## \[Unreleased\]\n)/$1\n### Added\n\n- Planted release entry ([#1](https:\/\/github.com\/chrysaor\/jaypay-rs\/pull\/1))\n/' "$1"
}

dir=$(copy_repo changelog-release)
plant_unreleased_entry "$dir/CHANGELOG.md"
expect_run "changelog release" pass "" changelog release "$dir/CHANGELOG.md" 9.0.0 2099-01-01
expect changelog pass "$dir"
expect_run "changelog notes" pass "pull/1" changelog notes "$dir/CHANGELOG.md" 9.0.0
expect_run "changelog release of an empty Unreleased" fail "Unreleased has no entries" changelog release "$dir/CHANGELOG.md" 9.0.1 2099-01-02
expect_run "changelog notes of a missing version" fail "no section for 8.8.8" changelog notes "$root/CHANGELOG.md" 8.8.8

repo="$work/changelog-entry"
git init --quiet --initial-branch main "$repo"
cp "$root/CHANGELOG.md" "$repo/"
in_repo() { git -C "$repo" -c user.name=selftest -c user.email=selftest@example.invalid "$@"; }
entry() { (cd "$repo" && changelog entry CHANGELOG.md base); }
in_repo add CHANGELOG.md && in_repo commit --quiet -m base && in_repo branch base
echo change >"$repo/change" && in_repo add change && in_repo commit --quiet -m "feat: change behaviour"
expect_run "changelog entry missing" fail "adds no line to Unreleased" entry
in_repo commit --quiet --allow-empty -m "docs: fix a typo" -m "Changelog: none"
expect_run "changelog entry waived by a Changelog: none trailer" pass "" entry
in_repo reset --quiet --hard HEAD~1
plant_unreleased_entry "$repo/CHANGELOG.md"
in_repo commit --quiet -am "feat: change behaviour with an entry"
expect_run "changelog entry added" pass "" entry
in_repo reset --quiet --hard base
plant_unreleased_entry "$repo/CHANGELOG.md"
changelog release "$repo/CHANGELOG.md" 9.0.0 2099-01-01 && in_repo commit --quiet -am "chore: release 9.0.0"
expect_run "changelog entry of a back-merge" pass "" entry

repo="$work/migrations"
migrations="$repo/backend/services/planted-service/migrations"
crate_migrations="$repo/backend/libs/planted-crate/migrations"
in_migrations() { git -C "$repo" -c user.name=selftest -c user.email=selftest@example.invalid "$@"; }
check_migrations() { python3 "$root/scripts/verify/check-migrations.py" "$repo"; }
undo_migrations() { in_migrations checkout --quiet -- . && in_migrations clean --quiet -fd; }
git init --quiet --initial-branch main "$repo"
mkdir -p "$migrations" "$crate_migrations"
echo 'create table planted (id bigint primary key);' >"$migrations/0001_schema.sql"
echo 'alter table planted add column name text;' >"$migrations/0003_name.sql"
echo 'create table planted_crate (id bigint primary key);' >"$crate_migrations/0001_crate.sql"
in_migrations add . && in_migrations commit --quiet -m "feat: planted migrations"
expect_run "migrations before the first release" pass "no release yet" check_migrations
echo 'alter table planted add column city text;' >"$migrations/0004_city.up.sql"
expect_run "migrations before the first release with a misnamed one" fail "0004_city.up.sql is not named" check_migrations
undo_migrations
shallow="$work/migrations-shallow"
git clone --quiet --depth 1 --no-tags "file://$repo" "$shallow"
expect_run "migrations in a shallow clone without tags" fail "fetch the history and the tags" python3 "$root/scripts/verify/check-migrations.py" "$shallow"
in_migrations tag v9.0.0
echo 'alter table planted add column city text;' >"$migrations/0004_city.sql"
expect_run "migrations with a new one above the released" pass "" check_migrations
undo_migrations
echo '-- edited' >>"$migrations/0001_schema.sql"
expect_run "migrations with a released one changed" fail "0001_schema.sql was released in v9.0.0 and changed" check_migrations
undo_migrations
rm "$migrations/0003_name.sql"
expect_run "migrations with a released one removed" fail "0003_name.sql was released in v9.0.0 and is gone" check_migrations
undo_migrations
echo 'alter table planted add column city text;' >"$migrations/0002_city.sql"
expect_run "migrations with a new one below a released" fail "0002_city.sql is numbered below or at 3" check_migrations
undo_migrations
echo 'alter table planted add column city text;' >"$migrations/0003_city.sql"
expect_run "migrations with a new one at a released number" fail "0003_city.sql is numbered below or at 3" check_migrations
undo_migrations
echo 'alter table planted add column city text;' >"$migrations/0004-city.sql"
expect_run "migrations with a misnamed new one" fail "0004-city.sql is not named" check_migrations
undo_migrations
echo '-- edited' >>"$crate_migrations/0001_crate.sql"
expect_run "migrations with a released one of a crate changed" fail "0001_crate.sql was released in v9.0.0 and changed" check_migrations
undo_migrations
rm "$crate_migrations/0001_crate.sql"
expect_run "migrations with a released one of a crate removed" fail "0001_crate.sql was released in v9.0.0 and is gone" check_migrations
undo_migrations
echo 'alter table planted_crate add column name text;' >"$crate_migrations/0001_name.sql"
expect_run "migrations with a new one of a crate at a released number" fail "0001_name.sql is numbered below or at 1" check_migrations
undo_migrations
echo 'alter table planted_crate add column name text;' >"$crate_migrations/0002_name.sql"
expect_run "migrations with a new one of a crate above the released" pass "" check_migrations
undo_migrations
echo 'alter table planted add column city text;' >"$migrations/0005_city.sql"
in_migrations add . && in_migrations commit --quiet -m "feat: planted city" && in_migrations tag v9.1.0
in_migrations switch --quiet --create release/9.0.1 v9.0.0
expect_run "migrations of a release branch compared with the release before it" pass "none of those released in v9.0.0 changed" check_migrations
in_migrations update-ref refs/remotes/origin/release/9.0.1 HEAD
in_migrations switch --quiet --create backport/9.0.1-7
expect_run "migrations of a backport without one" pass "none of those released in v9.0.0 changed" check_migrations
echo 'alter table planted add column street text;' >"$migrations/0006_street.sql"
in_migrations add . && in_migrations commit --quiet -m "fix: planted street"
expect_run "migrations with one in a backport" fail "0006_street.sql is a migration in a backport to release/9.0.1" check_migrations
in_migrations switch --quiet --detach
expect_run "migrations with one in the pull request of a backport" fail "0006_street.sql is a migration in a backport to release/9.0.1" \
  env MIGRATIONS_HEAD=backport/9.0.1-7 MIGRATIONS_BASE=release/9.0.1 python3 "$root/scripts/verify/check-migrations.py" "$repo"
expect_run "migrations with one in a pull request into a release branch from another branch" fail "is a migration in a backport to release/9.0.1" \
  env MIGRATIONS_HEAD=feature/7-street MIGRATIONS_BASE=release/9.0.1 python3 "$root/scripts/verify/check-migrations.py" "$repo"

dir=$(copy_repo migrations-edited)
in_copy() { git -C "$dir" -c user.name=selftest -c user.email=selftest@example.invalid "$@"; }
in_copy init --quiet --initial-branch main && in_copy add -A && in_copy commit --quiet -m "chore: copy" && in_copy tag v9.0.0
echo '-- edited' >>"$dir/backend/services/remittance-service/migrations/0001_schema_of_java_0_9_0.sql"
expect migrations fail "$dir" "0001_schema_of_java_0_9_0.sql was released in v9.0.0 and changed"
in_copy checkout --quiet -- .
git -C "$dir" rm --quiet backend/services/remittance-service/migrations/0001_schema_of_java_0_9_0.sql
expect migrations fail "$dir" "0001_schema_of_java_0_9_0.sql was released in v9.0.0 and is gone"

dir=$(copy_repo env-example)
echo 'DOCKER_HOST_IP=127.0.0.1' >>"$dir/infra/docker/.env.example"
expect env fail "$dir" DOCKER_HOST_IP

dir=$(copy_repo env-site)
perl -0pi -e 's/(\n  frontend-web:\n(?:    .*\n)*?    image: jaypay\/frontend-web\n)/$1    environment:\n      ZOOKEEPER_CONNECT: zookeeper:2181\n/' "$dir/infra/docker/compose.yaml"
expect env fail "$dir" ZOOKEEPER_CONNECT

dir=$(copy_repo env-watched-days-compose)
perl -pi -e 's/CASH_STATEMENT_WATCHED_DAYS: "5"/CASH_STATEMENT_WATCHED_DAYS: "4"/' "$dir/infra/docker/compose.yaml"
expect env fail "$dir" "compose.yaml: CASH_STATEMENT_WATCHED_DAYS of money-service is 4 but BANKING_STATEMENT_RECHECK_DAYS of banking-service is 5"

dir=$(copy_repo env-watched-days-prod)
perl -ni -e 'print unless /BANKING_STATEMENT_RECHECK_DAYS/' "$dir/deploy/envs/prod/service/banking-service.yaml"
perl -pi -e 's/CASH_STATEMENT_WATCHED_DAYS: "5"/CASH_STATEMENT_WATCHED_DAYS: "7"/' "$dir/deploy/envs/prod/service/money-service.yaml"
expect env fail "$dir" "deploy/envs/prod: CASH_STATEMENT_WATCHED_DAYS of money-service is 7 but BANKING_STATEMENT_RECHECK_DAYS of banking-service is 5"

dir=$(copy_repo env-business-time-zone)
perl -pi -e 's/BUSINESS_TIME_ZONE: Asia\/Tokyo/BUSINESS_TIME_ZONE: UTC/' "$dir/deploy/envs/prod/service/money-service.yaml"
expect env fail "$dir" "deploy/envs/prod: BUSINESS_TIME_ZONE of money-service is UTC but BUSINESS_TIME_ZONE of banking-service is Asia/Tokyo"

dir=$(copy_repo env-business-time-zone-of-payment)
perl -0pi -e 's/(\n  payment-service:\n(?:    .*\n)*?      BUSINESS_TIME_ZONE: )Asia\/Tokyo/$1UTC/' "$dir/infra/docker/compose.yaml"
expect env fail "$dir" "compose.yaml: BUSINESS_TIME_ZONE of money-service is Asia/Tokyo but BUSINESS_TIME_ZONE of payment-service is UTC"

dir=$(copy_repo scripts-seed)
printf '\n\nclass PlantedTest(unittest.TestCase):\n    def test_planted(self):\n        self.fail("planted")\n' >>"$dir/scripts/stack/test_seed.py"
expect scripts fail "$dir" test_planted

dir=$(copy_repo scripts-image-exception)
perl -pi -e 's/"expires": "\d{4}-/"expires": "2099-/' "$dir/image-exceptions.json"
expect scripts fail "$dir" "lasts at most 90 days"

dir=$(copy_repo scripts-zap-baseline)
perl -pi -e 's/"reason": "The match[^"]*"/"reason": "planted"/' "$dir/zap-baseline.json"
expect scripts fail "$dir" "accepted rule 10027: the reason says why the finding stays"

dir=$(copy_repo terraform)
printf 'locals {\n  misaligned   = 1\n}\n' >>"$dir/infra/terraform/examples/environment/main.tf"
expect_later terraform fail "$dir" misaligned

dir=$(copy_repo terraform-validate)
printf '\noutput "planted" {\n  value = var.planted\n}\n' >>"$dir/infra/terraform/examples/environment/main.tf"
expect_later terraform fail "$dir" "undeclared input variable"

dir=$(copy_repo terraform-test)
mkdir -p "$dir/infra/terraform/examples/environment/tests"
printf 'mock_provider "aws" {\n  mock_data "aws_iam_policy_document" {\n    defaults = {\n      json = "{}"\n    }\n  }\n\n  mock_data "aws_partition" {\n    defaults = {\n      partition = "aws"\n    }\n  }\n}\n\nrun "planted" {\n  command = plan\n\n  assert {\n    condition     = var.region == "planted"\n    error_message = "the planted test fails"\n  }\n}\n' >"$dir/infra/terraform/examples/environment/tests/planted.tftest.hcl"
expect_later terraform fail "$dir" "the planted test fails"

dir=$(copy_repo terraform-module)
perl -pi -e 's/status = "Enabled"/status = "Suspended"/' "$dir/infra/terraform/modules/state-bucket/main.tf"
expect_later terraform fail "$dir" "versioning is not enabled"

dir=$(copy_repo terraform-description)
perl -0pi -e 's/(variable "cluster" \{\n)  description = "[^"]*"\n  type        = string/$1  type = string/' "$dir/infra/terraform/modules/network/variables.tf"
expect_later terraform fail "$dir" "infra/terraform/modules/network: the variable cluster has no description"

dir=$(copy_repo terraform-output-description)
perl -0pi -e 's/(output "role" \{\n)  description = "[^"]*"\n  value       = /$1  value = /' "$dir/infra/terraform/modules/secrets/outputs.tf"
expect_later terraform fail "$dir" "infra/terraform/modules/secrets: the output role has no description"

dir=$(copy_repo terraform-readme)
perl -pi -e 's/The id of the VPC\./The identifier of the VPC./' "$dir/infra/terraform/modules/network/outputs.tf"
expect_later terraform fail "$dir" "modules/network/README.md is out of date"

dir=$(copy_repo actionlint)
printf 'on: push\njobs:\n  broken:\n    steps:\n      - run: "true"\n' >"$dir/.github/workflows/broken.yml"
expect actionlint fail "$dir" broken.yml

dir=$(copy_repo zizmor)
printf 'on: pull_request\npermissions: {}\njobs:\n  kept:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1\n' >"$dir/.github/workflows/kept.yml"
expect actionlint fail "$dir" artipacked

dir=$(copy_repo security-gate)
python3 -c 'import sys; path = sys.argv[1]; text = open(path).read(); open(path, "w").write(text.replace("trivy, gitleaks]", "trivy]"))' "$dir/.github/workflows/security.yml"
expect actionlint fail "$dir" "the job security does not need gitleaks"

dir=$(copy_repo security-notice)
python3 -c 'import sys; path = sys.argv[1]; text = open(path).read(); head, tail = text.rsplit("  notice:", 1); open(path, "w").write(head + "  notice:" + tail.replace("trivy, gitleaks]", "trivy]"))' "$dir/.github/workflows/security.yml"
expect actionlint fail "$dir" "the job notice does not need the jobs that security needs"

dir=$(copy_repo security-filter)
python3 -c 'import sys; path = sys.argv[1]; text = open(path).read(); open(path, "w").write(text.replace("            backend:\n              - '"'"'backend/**'"'"'\n", "            backend:\n              - '"'"'backend/**'"'"'\n              - '"'"'frontend/**'"'"'\n", 1))' "$dir/.github/workflows/security.yml"
expect actionlint fail "$dir" "a pull request that changes only frontend/apps/partner/src/keycloak.ts runs the filter backend"

dir=$(copy_repo security-everything)
python3 -c 'import sys; path = sys.argv[1]; text = open(path).read(); open(path, "w").write(text.replace("EVERYTHING: ${{ github.event_name != '"'"'pull_request'"'"' }}", "EVERYTHING: false"))' "$dir/.github/workflows/security.yml"
expect actionlint fail "$dir" "the languages are not all analysed on a push and on the weekly run"

dir=$(copy_repo charts-schema)
perl -pi -e 's/containerPort:/containerPorts:/' "$dir/deploy/charts/service/templates/deployment.yaml"
expect_later charts fail "$dir" containerPorts

dir=$(copy_repo charts-tag)
perl -pi -e 's/^(\s*tag:).*/$1 latest/; s/^(\s*pullPolicy:).*/$1 IfNotPresent/' "$dir/deploy/envs/local/frontend.yaml"
expect_later charts fail "$dir" "'latest' does not match pattern"

dir=$(copy_repo charts-digest)
perl -ni -e 'print unless /^    frontend: sha256:/' "$dir/deploy/charts/frontend/ci/registry.yaml"
expect_later charts fail "$dir" "image.digests pins no digest of frontend"

dir=$(copy_repo scripts-cluster-context)
perl -pi -e 's/kubectl --context "\$context"/kubectl/' "$dir/scripts/cluster/cluster.sh"
expect scripts fail "$dir" "test_every_call_names_the_context"

dir=$(copy_repo charts-authority)
perl -ni -e 'print unless /^authority:/' "$dir/deploy/charts/service/ci/authority.yaml"
expect_later charts fail "$dir" "service names /etc/jaypay/authority in DATABASE_URL but mounts no certificate authority"

dir=$(copy_repo charts-unpulled)
cp -R "$dir/deploy/envs/local" "$dir/deploy/envs/cloud"
perl -pi -e 's#^repoURL: .*#repoURL: https://example.invalid/jaypay.git#; s/^environment: .*/environment: cloud/; s/^namespace: .*/namespace: cloud/' "$dir/deploy/envs/cloud/gitops.yaml"
expect_later charts fail "$dir" "cloud: frontend-web uses imagePullPolicy Never"

dir=$(copy_repo charts-dependency)
perl -pi -e 's/^image: postgres:18\.7/image: postgres:17.0/' "$dir/deploy/envs/local/dependency/postgres.yaml"
expect charts fail "$dir" "postgres: image postgres:17.0"
expect charts fail "$dir" "run make dependency-images"
expect_run "dependency-images writes the image of compose.yaml" pass "" python3 "$dir/scripts/verify/check-deploy.py" "$dir" "$dir/build/charts" --write-dependency-images
expect_run "dependency-images leaves the checked-in values" pass "" diff -r deploy/envs "$dir/deploy/envs"

dir=$(copy_repo charts-built-dependency)
perl -pi -e 's/^FROM otel\/opentelemetry-collector-contrib:0\.167\.0/FROM otel\/opentelemetry-collector-contrib:0.166.0/' "$dir/infra/docker/otel-collector/Dockerfile"
expect_later charts fail "$dir" "differs from otel/opentelemetry-collector-contrib:0.166.0"

dir=$(copy_repo alert-area)
perl -ni -e 'print unless /"WorkerPanicked"/' "$dir/docs/alert-areas.json"
expect_run "every alert has an operator area" fail "WorkerPanicked appears 0 times" python3 "$dir/scripts/verify/alert_rules.py" "$dir"

dir=$(copy_repo charts-alert-misses-first-failure)
perl -ni -e 'print unless /^\s*or \(envoy_cluster_ratelimit_failure_mode_allowed unless/' "$dir/infra/docker/prometheus/alerts.yml"
expect_later charts fail "$dir" "the first failed call of a proxy creates the counter at 1"

dir=$(copy_repo charts-dependency-file)
rm "$dir/infra/docker/vault/encryption-key.sh"
expect_later charts fail "$dir" "files/vault/encryption-key.sh is empty or missing"

dir=$(copy_repo charts-workload)
rm "$dir/deploy/envs/local/service/event-flow-service.yaml"
expect_later charts fail "$dir" "no workload event-flow-service"

dir=$(copy_repo charts-env)
perl -ni -e 'print unless /SERVICE_BANKING_URL/' "$dir/deploy/envs/local/service/payment-service.yaml"
expect_later charts fail "$dir" "passes SERVICE_BANKING_URL but deploy/envs/local does not"

dir=$(copy_repo charts-job-env)
perl -ni -e 'print unless /KEYCLOAK_PASSWORD: KEYCLOAK_ADMIN_PASSWORD/' "$dir/deploy/envs/local/dependency/keycloak.yaml"
expect_later charts fail "$dir" "keycloak-config: compose.yaml passes KEYCLOAK_PASSWORD but deploy/envs/local does not"

dir=$(copy_repo charts-job-policy)
perl -pi -e 's/^(    http: \[)keycloak-config, (membership-service\])$/$1$2/' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect charts fail "$dir" "keycloak-config calls keycloak on port http, but no NetworkPolicy allows it"

dir=$(copy_repo charts-migration-credential)
perl -pi -e 's/^  DATABASE_PASSWORD: MONEY_DATABASE_PASSWORD$/  DATABASE_PASSWORD: MONEY_MIGRATOR_PASSWORD/' "$dir/deploy/envs/prod/service/money-service.yaml"
expect_later charts fail "$dir" "money-service: the Deployment reads the Secret key MONEY_MIGRATOR_PASSWORD, which only its migration Jobs may read"

dir=$(copy_repo charts-migration-job)
perl -0pi -e 's/\n  money-migrate:\n.*?\n\n/\n/s; s/      money-migrate:\n        condition: service_completed_successfully\n//' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "money-migrate: deploy/envs/local runs the Job money-migrate but compose.yaml does not"

dir=$(copy_repo charts-migration-connections)
perl -0pi -e 's/(\n  money-migrate:\n(?:.*\n)*?)    restart: "no"\n/$1/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "workloads can hold"

expect_run "the realm check against a fake Keycloak" pass "^OK$" python3 -m unittest discover -s "$root/scripts/stack" -p test_realm_check.py

dir=$(copy_repo charts-policy-port)
perl -pi -e 's/containerPort: 9092$/containerPort: 9093/' "$dir/deploy/charts/dependency/templates/kafka.yaml"
expect_later charts fail "$dir" "Service kafka port 9092 does not match a container port of StatefulSet kafka"

dir=$(copy_repo charts-policy-extra)
perl -0pi -e 's/(\n  banking-service:\n    http: \[)/$1event-flow-service, /' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect_later charts fail "$dir" "lets event-flow-service reach banking-service on port http, but nothing"

dir=$(copy_repo charts-policy-missing)
perl -0pi -e 's/(\n  membership-service:\n    http: \[[^\]]*)money-service, /$1/' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect_later charts fail "$dir" "money-service calls membership-service on port http, but no NetworkPolicy allows it"

dir=$(copy_repo charts-policy-gateway-missing)
perl -ni -e 'print unless /^  payment-service: \[http\]$/' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect_later charts fail "$dir" "the gateway calls payment-service on port http, but no NetworkPolicy allows it"

dir=$(copy_repo charts-policy-gateway-extra)
perl -pi -e 's/^(  remittance-service: \[http\])$/$1\n  vault: [http]/' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect_later charts fail "$dir" "lets the gateway reach vault on port http, but nothing"

dir=$(copy_repo charts-gateway-config)
perl -pi -e 's/^gatewayClassName: .*/$&\nconnectTimeout: 9s/' "$dir/infra/docker/gateway/values.yaml"
expect_later charts fail "$dir" "infra/docker/gateway/config/gateway.yaml differs from deploy/charts/gateway"

dir=$(copy_repo charts-gateway-role)
perl -pi -e 's/role: operator/role: owner/' "$dir/deploy/charts/gateway/values.yaml"
expect_later charts fail "$dir" "role"

dir=$(copy_repo charts-gateway-limit)
perl -pi -e 's/limit: signIn,/limit: signUp,/' "$dir/deploy/charts/gateway/values.yaml"
expect_later charts fail "$dir" "names the limit signUp, which is not a limit of its own in customerSite.limits"

dir=$(copy_repo charts-site-staff-header)
perl -ni -e 'print unless /- \{\{ \$\.Values\.staff\.nameHeader \}\}/' "$dir/deploy/charts/gateway/templates/customer-site.yaml"
expect_later charts fail "$dir" "the listener web passes X-JayPay-Staff from the client"

dir=$(copy_repo charts-site-sign-in-header)
perl -ni -e 'print unless /- \{\{ \$\.Values\.staff\.signedInHeader \}\}/' "$dir/deploy/charts/gateway/templates/customer-site.yaml"
expect_later charts fail "$dir" "the listener web passes X-JayPay-Staff-Auth-Time from the client"

dir=$(copy_repo charts-settlement-sign-in-claim)
perl -0pi -e 's/          - claim: auth_time\n            header: \{\{ \$\.Values\.staff\.signedInHeader \}\}\n//' "$dir/deploy/charts/gateway/templates/settlement-site.yaml"
expect_later charts fail "$dir" "does not write the claim auth_time into X-JayPay-Staff-Auth-Time"

dir=$(copy_repo charts-admin-sign-in-claim)
perl -0pi -e 's/(            header: \{\{ \$\.Values\.staff\.nameHeader \}\}\n)/$1          - claim: iat\n            header: {{ \$.Values.staff.signedInHeader }}\n/' "$dir/deploy/charts/gateway/templates/admin-console.yaml"
expect_later charts fail "$dir" "writes the claim iat into X-JayPay-Staff-Auth-Time"

dir=$(copy_repo charts-site-url)
perl -pi -e "s{'http://localhost:8090'}{'http://localhost:8095'}" "$dir/frontend/apps/partner/src/keycloak.ts"
expect_later charts fail "$dir" "jayPayUrl is http://localhost:8095, but the gateway listener web is http://localhost:8090"

dir=$(copy_repo charts-site-port)
perl -pi -e 's/"127\.0\.0\.1:8094:8094"/"127.0.0.1:8096:8094"/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "the listener partner of deploy/charts/gateway is on port 8094, but compose.yaml does not publish 8094:8094"

dir=$(copy_repo charts-site-realm)
perl -pi -e 's{PARTNER_SITE_URL: http://localhost:8094}{PARTNER_SITE_URL: http://localhost:8095}' "$dir/deploy/envs/local/dependency/keycloak.yaml"
expect_later charts fail "$dir" "deploy/envs/local: keycloak PARTNER_SITE_URL is http://localhost:8095"

dir=$(copy_repo charts-files-checksum)
perl -0pi -e 's/      \{\{- with include "dependency.filesChecksum" \. \}\}\n      annotations:\n        checksum\/files: \{\{ \. \}\}\n      \{\{- end \}\}\n//' "$dir/deploy/charts/dependency/templates/_helpers.tpl"
expect_later charts fail "$dir" "prometheus: mounts the ConfigMap prometheus-files without a checksum/files annotation"

dir=$(copy_repo charts-volume-group)
perl -ni -e 'print unless /^        fsGroup: /' "$dir/deploy/charts/dependency/templates/_helpers.tpl"
expect_later charts fail "$dir" "prometheus: claims a volume and its pods set fsGroup None, not their group 65534"

dir=$(copy_repo charts-policy-management)
perl -0pi -e 's/(\n  banking-service:\n(?:    .*\n)*?    management: \[)platform\/prometheus/$1frontend-web, platform\/prometheus/' "$dir/deploy/envs/local/network-policy/calls.yaml"
expect_later charts fail "$dir" "lets frontend-web reach the management port of banking-service, which only prometheus may reach"

dir=$(copy_repo charts-policy-default)
perl -pi -e 's/^  podSelector: \{\}$/  podSelector: {matchLabels: {app.kubernetes.io\/name: nothing}}/' "$dir/deploy/charts/network-policy/templates/network-policy.yaml"
expect_later charts fail "$dir" "no NetworkPolicy denies ingress to every pod by default"

dir=$(copy_repo charts-admission-missing)
rm "$dir/deploy/envs/prod/admission-policy/pods.yaml"
expect_later charts fail "$dir" "prod: no ValidatingAdmissionPolicy jaypay-prod-pinned-image"

dir=$(copy_repo charts-admission-deny-and-warn)
perl -pi -e 's/^validationActions: .*/validationActions: [Deny, Warn]/' "$dir/deploy/envs/local/admission-policy.yaml"
expect_later charts fail "$dir" "validationActions"

dir=$(copy_repo charts-admission-local-refuses)
perl -pi -e 's/^validationActions: .*/validationActions: [Deny, Audit]/' "$dir/deploy/envs/local/admission-policy.yaml"
expect_later charts fail "$dir" "local: the binding jaypay-local-pinned-image has the actions .*, not Warn"

dir=$(copy_repo charts-admission-environment-repository-warns)
perl -pi -e 's/^REFUSAL = .*/REFUSAL = "validationActions: [Warn, Audit]"/' "$dir/scripts/release/promotion.py"
expect_later charts fail "$dir" "dev of the environment repository: the binding jaypay-dev-pinned-image has the actions .*, not Deny"

dir=$(copy_repo charts-admission-ephemeral)
perl -pi -e 's/resources: \[pods, pods\/ephemeralcontainers\]/resources: [pods]/' "$dir/deploy/charts/admission-policy/templates/_helpers.tpl"
expect_later charts fail "$dir" "the policy jaypay-local-pinned-image must match the creation and the update of pods and pods/ephemeralcontainers"

dir=$(copy_repo charts-admission-namespace)
perl -pi -e 's/^(        kubernetes\.io\/metadata\.name: ).*/$1local/' "$dir/deploy/charts/admission-policy/templates/_helpers.tpl"
expect_later charts fail "$dir" "dev: the binding jaypay-dev-pinned-image must select the namespace dev and nothing else"

dir=$(copy_repo charts-admission-shared-name)
perl -pi -e 's/^jaypay-\{\{ \.root\.Release\.Namespace \}\}-/jaypay-/' "$dir/deploy/charts/admission-policy/templates/_helpers.tpl"
expect_later charts fail "$dir" "the ValidatingAdmissionPolicy jaypay-non-root is not one of the rules of"

dir=$(copy_repo charts-admission-project)
perl -0pi -e 's/  clusterResourceWhitelist:\n(?:    .*\n)*/  clusterResourceWhitelist: []\n/' "$dir/deploy/charts/gitops/templates/appproject.yaml"
expect_later charts fail "$dir" "the AppProject local must allow exactly the ValidatingAdmissionPolicies and their bindings named jaypay-local-\*"

dir=$(copy_repo charts-policy-port)
perl -pi -e 's/(SERVICE_MEMBERSHIP_URL: http:\/\/membership-service):8080/$1:9999/' "$dir/deploy/envs/local/service/banking-service.yaml"
expect_later charts fail "$dir" "points at membership-service:9999, a port that the Service membership-service does not expose"

dir=$(copy_repo charts-port-address)
perl -pi -e 's/"127\.0\.0\.1:3030:3000"/"3030:3000"/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "grafana: compose.yaml publishes port 3030 on every address"

dir=$(copy_repo charts-root-user)
perl -0pi -e 's/(\n  prometheus:\n(?:    .*\n)*?    user: )"65534:65534"/$1"0:0"/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "prometheus: compose.yaml runs it as 0:0"

dir=$(copy_repo charts-collector-writes-docker-logs)
perl -pi -e 's#- /var/lib/docker/containers:/var/lib/docker/containers:ro#- /var/lib/docker/containers:/var/lib/docker/containers#' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "otel-collector: compose.yaml runs it as 0:0"

dir=$(copy_repo charts-collector-writes-another-volume)
perl -pi -e 's#- otel-collector-state:/var/lib/otelcol#- otel-collector-state:/var/lib/other#' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "otel-collector: compose.yaml runs it as 0:0"

dir=$(copy_repo charts-collector-reads-other-containers)
perl -0pi -e 's/\n      - type: filter\n        expr: [^\n]*//' "$dir/infra/docker/otel-collector/config.yaml"
expect_later charts fail "$dir" "compose: an unexpected log record"

dir=$(copy_repo charts-collector-stores-the-root-token-of-vault)
perl -0pi -e 's/\n      - type: filter\n        expr: .body matches [^\n]*//' "$dir/infra/docker/otel-collector/config.yaml"
expect_later charts fail "$dir" "compose: an unexpected log record"

dir=$(copy_repo charts-collector-without-labels)
perl -ni -e 'print unless /^    labels: jaypay\.logs/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "compose: no log record"

dir=$(copy_repo charts-dependency-user)
perl -pi -e 's/^user: 65534$/user: 1/' "$dir/deploy/envs/platform/dependency/prometheus.yaml"
expect_later charts fail "$dir" "prometheus: deploy/envs/local runs it as 1:65534, compose.yaml as 65534:65534"

dir=$(copy_repo charts-scratch)
perl -ni -e 'print unless m{^  - /home/vault$}' "$dir/deploy/envs/local/dependency/vault.yaml"
expect_later charts fail "$dir" "vault: deploy/envs/local mounts emptyDir volumes at"

dir=$(copy_repo charts-secret)
printf 'apiVersion: v1\nkind: Secret\nmetadata:\n  name: {{ .Release.Name }}\nstringData:\n  planted: "1"\n' >"$dir/deploy/charts/frontend/templates/secret.yaml"
expect_later charts fail "$dir" "renders the Secret frontend-web"

dir=$(copy_repo charts-applicationset)
perl -pi -e 's/^(\s*)selfHeal: true/$1selfHeal: true\n$1selfHealing: true/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "additional properties 'selfHealing' not allowed"

dir=$(copy_repo charts-applicationset-environment-repository)
perl -pi -e 's/pathParamPrefix:/pathParamPrefixes:/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "additional properties 'pathParamPrefixes' not allowed"

dir=$(copy_repo charts-argocd-policy-first)
perl -pi -e 's{admission-policy/pods[.]yaml}{*/*.yaml}' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "bootstrap must select only native policies at the pinned commit"

dir=$(copy_repo charts-argocd-delete-applications)
perl -pi -e 's/applicationsSync: create-update/applicationsSync: sync/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "must retain Applications when generator inputs disappear"

dir=$(copy_repo charts-argocd-sources)
perl -pi -e 's/- \{\{ \.Values\.environmentRepoURL \}\}/- "*"/' "$dir/deploy/charts/gitops/templates/appproject.yaml"
expect_later charts fail "$dir" "AppProject dev must allow only the configured repositories"

dir=$(copy_repo charts-argocd-destination)
perl -pi -e 's/namespace: \{\{ \.Values\.namespace \}\}/namespace: argocd/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "ApplicationSet local must target only the configured namespace"

dir=$(copy_repo charts-argocd-generator)
perl -pi -e 's/repoURL: \{\{ \.Values\.environmentRepoURL \}\}/repoURL: {{ .Values.chartRepoURL }}/ if /repoURL/ && ++$n == 2' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "ApplicationSet dev must discover files in the configured repository"

dir=$(copy_repo charts-argocd-template)
perl -pi -e 's/^  goTemplate: true/  templatePatch: |\n    spec:\n      destination:\n        namespace: argocd\n  goTemplate: true/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "ApplicationSet local must use the checked template"

dir=$(copy_repo charts-argocd-identity)
perl -pi -e 's/^environment: local$/environment: dev/' "$dir/deploy/envs/local/gitops.yaml"
expect_later charts fail "$dir" "expected one AppProject and ApplicationSet named local in argocd"

dir=$(copy_repo charts-argocd-matrix)
perl -pi -e 's/^    - matrix:$/    - matrix:\n        template:\n          metadata: {}\n          spec:\n            project: dev\n            destination:\n              namespace: argocd\n              server: https:\/\/kubernetes.default.svc/' "$dir/deploy/charts/gitops/templates/applicationset.yaml"
expect_later charts fail "$dir" "ApplicationSet dev must use the checked template"

dir=$(copy_repo charts-argocd-reader)
perl -pi -e 's/applications, get,/applications, *,/' "$dir/deploy/examples/argocd/argocd-rbac-cm.yaml"
expect_later charts fail "$dir" "expected No for example:money-readers sync applications dev/dev-money-service"

dir=$(copy_repo charts-argocd-sibling)
perl -pi -e 's#dev/dev-money-service,#dev/dev-money-*,#' "$dir/deploy/examples/argocd/argocd-rbac-cm.yaml"
expect_later charts fail "$dir" "expected No for example:money-readers get applications dev/dev-money-"

dir=$(copy_repo charts-argocd-version)
perl -pi -e 's/^ARGOCD_INSTALL_SHA256=.*/ARGOCD_INSTALL_SHA256=0000000000000000000000000000000000000000000000000000000000000000/' "$dir/scripts/verify/verify.sh"
expect_later charts fail "$dir" "argocd: core-install.yaml of"

dir=$(copy_repo charts-kyverno-version)
perl -pi -e 's/^KYVERNO_CHART_SHA256=.*/KYVERNO_CHART_SHA256=0000000000000000000000000000000000000000000000000000000000000000/' "$dir/scripts/verify/verify.sh"
expect_later charts fail "$dir" "kyverno: the chart of"

dir=$(copy_repo charts-image-policy-action)
perl -pi -e 's/^    - Warn$/    - Deny/' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "deploy/kyverno/local: the ImageValidatingPolicy jaypay-provenance-warn: its validationActions are"

dir=$(copy_repo charts-image-policy-subject)
perl -pi -e 's/subjectRegExp: \^/subjectRegExp: /' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "accepts https://example.com/https://github.com/"

dir=$(copy_repo charts-image-policy-ref)
perl -pi -e 's{release\\\.yml\@refs/.*\$$}{release\\.yml\@}' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "release.yml@refs/heads/main, which is not"

dir=$(copy_repo charts-image-policy-containers)
perl -pi -e 's{expression: images\.all\(kind, images\[kind\]\.all\(image, (.*) > 0\)\)$}{expression: images.containers.map(image, $1).all(count, count > 0)}' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "checks the image of every container, init container and ephemeral container"

dir=$(copy_repo charts-image-policy-tlog)
perl -pi -e 's{^(\s+)ctlog:$}{$1ctlog:\n$1  insecureIgnoreTlog: true}' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "its attestor must be cosign keyless with the transparency log"

dir=$(copy_repo charts-image-policy-updates)
perl -0pi -e 's/  matchConditions:\n    - name: images-change\n      expression: >-\n        [^\n]*\n//g' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "it must skip an update that changes no image"

dir=$(copy_repo charts-kyverno-disruption)
perl -ni -e 'print unless /^  - disruption\.yaml$/' "$dir/deploy/kyverno/cluster/kustomization.yaml"
expect_later charts fail "$dir" "deploy/kyverno/cluster: kyverno-admission-controller runs 2 replicas and needs one PodDisruptionBudget"

dir=$(copy_repo charts-image-policy-images)
perl -pi -e 's{glob: (\S+)/jaypay-rs-\*}{glob: $1/*}' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "it must match the images"

dir=$(copy_repo charts-image-policy-same-check)
perl -0pi -e 's/(.*)rekor\.sigstore\.dev/${1}rekor.example.com/s' "$dir/deploy/kyverno/policy.yaml"
expect_later charts fail "$dir" "must check the same images in the same way"

dir=$(copy_repo charts-image-policy-failure)
perl -pi -e 's/value: Ignore$/value: Fail/' "$dir/deploy/kyverno/local/kustomization.yaml"
expect_later charts fail "$dir" "deploy/kyverno/local: the ImageValidatingPolicy jaypay-provenance-deny: it sets failurePolicy Fail, not Ignore"

dir=$(copy_repo charts-kyverno-controllers)
perl -0pi -e 's/backgroundController:\n  enabled: false/backgroundController:\n  enabled: true/' "$dir/deploy/kyverno/values.yaml"
expect_later charts fail "$dir" "turn the background, cleanup and reports controllers off"

dir=$(copy_repo charts-kyverno-admission-reports)
perl -0pi -e 's/admissionReports:\n    enabled: false/admissionReports:\n    enabled: true/' "$dir/deploy/kyverno/values.yaml"
expect_later charts fail "$dir" "writes admission reports"

dir=$(copy_repo charts-argocd-patch)
perl -pi -e 's/name: argocd-repo-server$/name: argocd-repo-servers/' "$dir/deploy/argocd/local/kustomization.yaml"
expect_later charts fail "$dir" "argocd-repo-server does not mount jaypay-git"

dir=$(copy_repo charts-envoy-gateway-version)
perl -pi -e 's/^ENVOY_GATEWAY_INSTALL_SHA256=.*/ENVOY_GATEWAY_INSTALL_SHA256=0000000000000000000000000000000000000000000000000000000000000000/' "$dir/scripts/verify/verify.sh"
expect_later charts fail "$dir" "envoy-gateway: install.yaml of"

dir=$(copy_repo charts-envoy-gateway-image)
perl -pi -e 's{image: docker.io/envoyproxy/ratelimit:.*}{image: docker.io/envoyproxy/ratelimit:planted}' "$dir/deploy/envoy-gateway/local/envoy-gateway-config.yaml"
expect_later charts fail "$dir" "does not run docker.io/envoyproxy/ratelimit"

dir=$(copy_repo charts-envoy-gateway-tag)
perl -pi -e 's{(image: docker.io/envoyproxy/ratelimit:a7a61514)\@sha256:[0-9a-f]+}{$1}' "$dir/deploy/envoy-gateway/local/envoy-gateway-config.yaml"
expect_later charts fail "$dir" "runs docker.io/envoyproxy/ratelimit:a7a61514 by tag, pin it by digest"

dir=$(copy_repo charts-compose-identity)
perl -pi -e 's/validationType: Strict/validationType: Disabled/' "$dir/deploy/charts/gateway/templates/standalone-identity.yaml"
expect_later charts fail "$dir" "Compose must limit strict Lua validation"

dir=$(copy_repo charts-compose-declared)
perl -pi -e 's/^  SERVICE_IDENTITY: proven$/  SERVICE_IDENTITY: declared/' "$dir/infra/docker/compose.yaml"
expect_later charts fail "$dir" "money-service: SERVICE_IDENTITY is declared in compose.yaml, and a service of the default Compose stack takes no name without its proof"

dir=$(copy_repo charts-compose-identity-plan)
perl -0pi -e 's/"payment-service-jobs": \[\n    "money-service"\n  \]/"payment-service-jobs": []/' "$dir/infra/docker/compose-identity/plan.json"
expect_later charts fail "$dir" "plan.json differs from the destinations compose.yaml names, run make identity-plan"

dir=$(copy_repo charts-compose-gateway-lua)
perl -ni -e 'print unless /enableLua/' "$dir/infra/docker/gateway/envoy-gateway.yaml"
expect_later charts fail "$dir" "so the gateway of Compose skips the service tokens"

dir=$(copy_repo charts-gateway-limit-query)
perl -pi -e 's{printf "\(\?:%s\)\(\?:\\\\\?\.\*\)\?"}{printf "%s"}' "$dir/deploy/charts/gateway/templates/customer-site.yaml"
expect_later charts fail "$dir" "counts POST /api/membership/memberships, but not the same request with a query string"

dir=$(copy_repo charts-keycloak-password-list)
perl -ni -e 'print if /./' "$dir/infra/docker/keycloak/password-blacklists/common-passwords.txt"
expect_later charts fail "$dir" "customer.json refuses the passwords of common-passwords.txt, which has 30 lines"

dir=$(copy_repo charts-dashboard-subquery)
perl -pi -e "s/(SpanId FROM otel\.otel_traces WHERE \\\$__timeFilter\(Timestamp\)) AND match\(ResourceAttributes\['deployment\.environment\.name'\], '\^\(\\\$env\)\\\$'\)/\$1/" "$dir/infra/docker/grafana/dashboards/traces.json"
expect_later charts fail "$dir" "the variable trace_id of traces.json reads grafana-clickhouse-datasource without"

dir=$(copy_repo charts-dashboard-selector)
perl -pi -e 's/(http_server_requests_seconds_sum\{job=\\"jaypay\\"), namespace=~\\"\$env\\"/$1/' "$dir/infra/docker/grafana/dashboards/service-overview.json"
expect_later charts fail "$dir" "the panel HTTP mean latency of service-overview.json reads prometheus without"

dir=$(copy_repo charts-dashboard-all)
perl -ni -e 'print unless /"allValue": "\.\*"/' "$dir/infra/docker/grafana/dashboards/logs.json"
expect_later charts fail "$dir" "logs.json has no single-select variable env with All as"

dir=$(copy_repo charts-gateway-field)
perl -pi -e 's/^(\s*)protocol: HTTP/$1protocol: HTTP\n$1planted: true/' "$dir/deploy/charts/gateway/templates/gateway.yaml"
expect_later charts fail "$dir" "additional properties 'planted' not allowed"

dir=$(copy_repo dependencies)
expect dependencies pass "$dir"
perl -pi -e 's/^license = "MIT"$/license = "GPL-3.0-only"/' "$dir/backend/Cargo.toml"
expect dependencies fail "$dir" "GPL-3.0-only"

dir=$(copy_repo dependencies-npm)
perl -0pi -e 's|("node_modules/cross-spawn": \{\s+"version": ")[0-9.]+|${1}7.0.6|' "$dir/frontend/package-lock.json"
expect npm fail "$dir" "cross-spawn"

dir=$(copy_repo npm-install-script)
expect npm pass "$dir"
perl -0pi -e 's|("node_modules/cross-spawn": \{\s+"version": "[0-9.]+",)|$1\n      "hasInstallScript": true,|' "$dir/frontend/package-lock.json"
expect npm fail "$dir" "cross-spawn .* has an install script and is not listed with a reason"

dir=$(copy_repo npm-licence)
perl -0pi -e 's|("node_modules/cross-spawn": \{.*?"license": ")MIT|${1}GPL-3.0-only|s' "$dir/frontend/package-lock.json"
expect npm fail "$dir" "cross-spawn .* has the licence GPL-3.0-only"

dir=$(copy_repo npm-scripts-on)
printf 'ignore-scripts=false\nmin-release-age=5\n' >"$dir/frontend/.npmrc"
expect npm fail "$dir" "does not turn install scripts off"

dir=$(copy_repo dependencies-archive)
perl -pi -e 's/^(CARGO_DENY_SHA256_[A-Z0-9_]+=)[0-9a-f]{4}/${1}0000/' "$dir/scripts/verify/verify.sh"
expect dependencies fail "$dir" "does not match its pinned SHA-256"

dir=$(copy_repo models)
expect models pass "$dir"
perl -pi -e 's/CASE Rule = "Id" -> i > high/CASE Rule = "Id" -> genAt[i] = epoch/' "$dir/docs/models/settlement-gate/ReviewGate.tla"
expect models fail "$dir" "id_order: was to violate one of Covers and passed"

dir=$(copy_repo models-chosen-rule)
perl -pi -e 's/\(Rule = "Optimistic" \/\\ status = "closed"\)/(status = "closed")/' "$dir/docs/models/settlement-gate/Retry.tla"
expect models fail "$dir" "fenced: was to pass and did not: Invariant OnePossibleEffect is violated"

dir=$(copy_repo models-tools)
perl -pi -e 's/^(TLA_TOOLS_SHA256=)[0-9a-f]{4}/${1}0000/' "$dir/scripts/verify/verify.sh"
expect models fail "$dir" "do not match their pinned SHA-256"

settle
[ "$failures" -eq 0 ] || { echo "$failures self-test case(s) failed"; exit 1; }
echo "verify.sh catches every planted failure: $ran of $cases cases ran in share $share"
