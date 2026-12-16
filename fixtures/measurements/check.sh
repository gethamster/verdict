#!/bin/sh
# Each control is called three times against its unchanged parent.
set -u
readings() {
    a=$("$1") || return 42
    b=$("$1") || return 42
    c=$("$1") || return 42
    [ -n "$a" ] && [ "$a" = "$b" ] && [ "$b" = "$c" ] || return 42
    printf '%s' "$a"
}
baseline_status=0
candidate_status=0
baseline=$(readings "$BASELINE_CONTROL") || baseline_status=$?
candidate=$(readings "$CANDIDATE_CONTROL") || candidate_status=$?
[ "$baseline_status" -eq 0 ] && [ "$candidate_status" -eq 0 ] || exit 42
if [ "${1:-comparison}" = baseline ]; then exit 0; fi
[ "$baseline" = "$candidate" ]
