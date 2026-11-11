#!/bin/sh
# Progress never interleaves with check output. Without -q, with --jobs 3,
# checks alpha and bravo print through talk.sh at the same time (40 lines
# each, in pieces, a 1000-character line and a last line without a newline)
# while six short checks, blip1 to blip6, start and end beside them, so
# progress lines are printed while check output streams. Then:
# - every line the talkers print is shown whole, once, alone on its line,
#   tagged with its check's id and in order, and a line holding check output
#   holds nothing else: no other check's id and no waiting count before it,
#   nothing after it (progress.py --payload);
# - every check still has its start and end lines, and every progress line
#   is right, so none was cut or merged (--events);
# - stderr holds no carriage return or escape sequence (lines are written
#   whole, not redrawn) and ends with a newline.
# The scenario contract says `parallel = true`, so --jobs decides how many
# checks run at once.
. "$(dirname "$0")/../../lib/lib.sh"
. "$HERE/common.sh"
P="$W/p"; mkdir -p "$P"
talker() {
  printf '[[check]]\nid = "%s"\nrun = "touch %s/%s.start; %s/talk.sh %s %s %s/barrier; s=$?; touch %s/%s.end; exit $s"\nexpect = "%s-done"\n\n' \
    "$1" "$M" "$1" "$HERE" "$2" "$3" "$W" "$M" "$1" "$2"
  printf '[[obligation]]\nid = "%s"\nclaim = "%s passes"\nfalsifier = "it fails"\ncheck = "%s"\n\n' "$1" "$1" "$1"
}
{
  talker alpha AAA BBB
  talker bravo BBB AAA
  for i in 1 2 3 4 5 6; do marked "blip$i" 0.1; done
} | contract "$P" p 'parallel = true'
commit "$P"
mkdir "$W/meet"
printf '%s\n' "$W/meet" > "$W/barrier"
timed run "$OV" run --jobs 3 --store memory "$P"
echo "run: exit $RC in ${SECS}s"
[ "$RC" = 0 ] || fail "exit $RC, want 0 (accept) $(cerr run)"
progress run --payload alpha=AAA,bravo=BBB --events \
  --checks alpha=pass:0.6,bravo=pass:0.6,blip1=pass:0.1,blip2=pass:0.1,blip3=pass:0.1,blip4=pass:0.1,blip5=pass:0.1,blip6=pass:0.1
finish
