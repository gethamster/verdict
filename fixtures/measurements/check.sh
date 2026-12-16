#!/bin/sh
# Each control supplies three independent readings of its unchanged parent.
set -eu
readings() {
    a=$(sed -n '1p' "$1")
    b=$(sed -n '2p' "$1")
    c=$(sed -n '3p' "$1")
    [ -n "$a" ] && [ "$a" = "$b" ] && [ "$b" = "$c" ] || return 42
    printf '%s' "$a"
}
baseline=$(readings "$BASELINE_CONTROL") || exit 42
candidate=$(readings "$CANDIDATE_CONTROL") || exit 42
if [ "${1:-comparison}" = baseline ]; then exit 0; fi
[ "$baseline" = "$candidate" ]
