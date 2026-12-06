#!/bin/sh
set -eu
to="$1"
for manifest in Cargo.toml Cargo.lock rust-toolchain.toml $(find libs services -name Cargo.toml); do
  mkdir -p "$to/$(dirname "$manifest")"
  cp "$manifest" "$to/$manifest"
done
for crate in $(find libs services -name Cargo.toml -exec dirname {} \;); do
  mkdir -p "$to/$crate/src"
  if [ -f "$crate/src/lib.rs" ]; then : >"$to/$crate/src/lib.rs"; fi
  if [ -f "$crate/src/main.rs" ]; then echo 'fn main() {}' >"$to/$crate/src/main.rs"; fi
  for example in "$crate"/examples/*.rs; do
    [ -f "$example" ] || continue
    mkdir -p "$to/$crate/examples"
    echo 'fn main() {}' >"$to/$example"
  done
done
