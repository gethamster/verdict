#!/bin/sh
# The option is documented where --jobs is: `oss-verdict run --help` and
# docs/cli.md each mention both --fail-fast and OSS_VERDICT_FAIL_FAST. What
# the text says is for review; this only checks it is there.
. "$(dirname "$0")/../../lib/lib.sh"
cli help "$OV" run --help
[ "$RC" = 0 ] || fail "run --help: exit $RC, want 0 $(cerr help)"
for w in --fail-fast OSS_VERDICT_FAIL_FAST; do
  grep -qF -- "$w" "$W/help.out" || fail "run --help does not mention $w"
  grep -qF -- "$w" docs/cli.md || fail "docs/cli.md does not mention $w"
done
finish
