#!/bin/sh
# Check that the Dagger engine's cache, images included, fits the checks' disk
# budget after `dagger call check`.
#   scripts/engine-cache-budget.sh              # budget 15 GB
#   scripts/engine-cache-budget.sh 20000000000  # budget in bytes
# It reads the size of the engine's state directory in the container the Dagger
# CLI runs the engine in (dagger-engine-<engineVersion in dagger.json>), since
# Dagger's own cache listing leaves out cache volumes and image blobs. It
# measures the whole engine, so it means something only on an engine that holds
# these checks alone: a CI runner's, or a local one after
# `dagger core engine local-cache prune`.
set -eu
budget=${1:-15000000000}
version=$(sed -n 's/.*"engineVersion": *"\([^"]*\)".*/\1/p' dagger.json)
# The checks' own results are judged elsewhere; here they only fill the cache.
dagger call check >/dev/null 2>&1 || true
kib=$(docker exec "dagger-engine-$version" du -sk /var/lib/dagger | cut -f1)
awk -v bytes="$((kib * 1024))" -v budget="$budget" 'BEGIN {
  printf "engine cache: %.1f GB of a %.1f GB budget\n", bytes / 1e9, budget / 1e9
  exit (bytes + 0 > 0 && bytes + 0 <= budget + 0) ? 0 : 1
}'
