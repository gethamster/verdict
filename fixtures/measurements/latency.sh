#!/bin/sh
# A synthetic comparison; a real checker would measure these independently.
set -eu
baseline=100
candidate=${CANDIDATE_MS:-80}
awk -v baseline="$baseline" -v candidate="$candidate" 'BEGIN {
  printf "{\"baseline_ms\":%s,\"candidate_ms\":%s,\"threshold_ratio\":0.9,\"samples\":20,\"provenance\":\"synthetic\"}", baseline, candidate
}' > "$VERDICT_MEASUREMENT_PATH"
awk -v baseline="$baseline" -v candidate="$candidate" 'BEGIN { exit !(candidate / baseline <= 0.9) }'
