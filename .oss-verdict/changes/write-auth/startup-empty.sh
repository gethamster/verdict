#!/bin/sh
# An empty credential list stops the server: it exits non-zero, names the
# variable and that it is empty, and never listens.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/auth.sh"
refuses empty-array OSS_VERDICT_CREDENTIALS='[]' && {
  says empty-array 'OSS_VERDICT_CREDENTIALS' "names the variable"
  says empty-array 'empty|no credential|at least one|no entr' "says the list is empty"
}
refuses empty-array-spaced OSS_VERDICT_CREDENTIALS=' [ ] ' && says empty-array-spaced 'OSS_VERDICT_CREDENTIALS' "names the variable"
finish
