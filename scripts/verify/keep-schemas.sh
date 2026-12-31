#!/usr/bin/env bash
set -euo pipefail

used=$1 kept=$2
for schema in "$used"/*; do
  [ -f "$schema" ] || continue
  name=${schema##*/}
  [ -f "$kept/$name" ] || ln "$schema" "$kept/$name" 2>/dev/null || [ -f "$kept/$name" ]
  rm -f "$schema"
done
