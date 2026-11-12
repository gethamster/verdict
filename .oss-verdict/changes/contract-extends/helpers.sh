# Shared by this change's scenarios, sourced after ../../lib/lib.sh.
#
# base VERSION: on stdout, the contract every scenario starts from, for
# project p and thread t: the check `tests` (run, expect, a timeout, one
# listed file and two inputs) with the mandatory obligation `pass`, and the
# check `lint` (run only) with the optional obligation `clean`. The files it
# names do not exist: `extends` reads the two contract files and nothing
# else.
base() {
  cat <<TOML
project = "p"
thread = "t"
version = $1

[[check]]
id = "tests"
run = "cargo test"
expect = "ok"
timeout_secs = 60
files = ["a.sh"]
inputs = ["src/a", "Cargo.lock"]

[[check]]
id = "lint"
run = "cargo clippy"

[[obligation]]
id = "pass"
claim = "The tests pass."
falsifier = "a test fails"
check = "tests"
origin = "maintainer_request"

[[obligation]]
id = "clean"
claim = "No lint."
falsifier = "a lint"
check = "lint"
mandatory = false
TOML
}
# edited FILE VERSION [FROM TO]...: write base VERSION to FILE with each
# text FROM replaced, once, by TO; in both, `\n` is a new line. Stops the
# scenario when a FROM is not there.
edited() {
  efile=$1 ever=$2; shift 2
  base "$ever" > "$efile"
  python3 -I -c 'import sys
path, edits = sys.argv[1], sys.argv[2:]
text = open(path).read()
edits = [e.replace("\\n", "\n") for e in edits]
for old, new in zip(edits[0::2], edits[1::2]):
    if old not in text:
        print("FAIL: setup: the contract holds no %r" % old)
        sys.exit(1)
    text = text.replace(old, new, 1)
open(path, "w").write(text)' "$efile" "$@"
}
# ext NAME EXIT ARGS...: `extends ARGS` exits EXIT, with nothing on stderr
# when EXIT is 0 or 1.
ext() {
  xname=$1 xwant=$2; shift 2
  cli "$xname" "$OV" extends "$@"; want "$xname" "$xwant"
  case $xwant in 0|1)
    [ ! -s "$W/$xname.err" ] || fail "$xname: stderr is not empty: $(cerr "$xname")" ;;
  esac
}
# out NAME TEXT: NAME's stdout is exactly TEXT (its lines, without the last
# newline).
out() {
  [ "$(cat "$W/$1.out")" = "$2" ] \
    || fail "$1: stdout is \"$(head -c 600 "$W/$1.out" | tr '\n' '|')\", want \"$(printf '%s' "$2" | tr '\n' '|')\""
}
# refused NAME FROM TO LINES: base 2 with FROM replaced by TO does not
# extend base 1 ($W/old.toml): exit 1, and stdout is exactly LINES.
refused() {
  edited "$W/$1.toml" 2 "$2" "$3"
  ext "$1" 1 "$W/old.toml" "$W/$1.toml"; out "$1" "$4"
  echo "$1: $(tr '\n' '|' < "$W/$1.out")"
}
