#!/bin/sh
# A Markdown document's contract block is the contract file. Project r (one
# file, committed). Outside it: x.toml, a contract whose check is `true`;
# scope.md, a document holding that same text in its one
# "```toml oss-verdict-contract" block, between prose, a plain toml block
# (`project = "other"`) and an sh block; bad.md, a document whose contract's
# check is `false`.
#  - `freeze --contract scope.md` on store A and `freeze --contract x.toml`
#    on store B: both exit 0 and print the same contract digest.
#  - On store A, where only the document was frozen: `run --contract x.toml`
#    exits 0 (the TOML file is that frozen contract), then
#    `show --contract scope.md` exits 0.
#  - On store B, where only the TOML file was frozen:
#    `run --contract scope.md` exits 0.
#  - bad.md: freeze exits 0, `run` exits 1.
. "$(dirname "$0")/../../lib/lib.sh"
# doc FILE: a document whose contract block holds the text on stdin.
doc() {
  { printf '# Scope\n\nWhat is built.\n\n```toml\nproject = "other"\n```\n\n'
    printf '```toml oss-verdict-contract\n'; cat; printf '```\n\n'
    printf 'How to try it:\n\n```sh\necho hi\n```\n'; } > "$1"
}
P="$W/r"; mkdir -p "$P"; echo a > "$P/a"; commit "$P"
check a true | mk "$W" x.toml main
doc "$W/scope.md" < "$W/x.toml"
A="sqlite://$W/a.db"; B="sqlite://$W/b.db"

cli fa "$OV" freeze --store "$A" --contract "$W/scope.md" "$P"; want fa 0
cli fb "$OV" freeze --store "$B" --contract "$W/x.toml" "$P"; want fb 0
echo "document: $(frozen fa); toml: $(frozen fb)"
case "$(frozen fa)" in sha256:*) ;; *) fail "fa: no digest printed: $(cat "$W/fa.out")" ;; esac
[ "$(frozen fa)" = "$(frozen fb)" ] || fail "the document froze to $(frozen fa), the TOML file to $(frozen fb)"

cli ra "$OV" run -q --store "$A" --contract "$W/x.toml" "$P"; want ra 0
cli sa "$OV" show --store "$A" --contract "$W/scope.md" "$P"; want sa 0
cli rb "$OV" run -q --store "$B" --contract "$W/scope.md" "$P"; want rb 0

check a false | mk "$W" bad.toml bad
doc "$W/bad.md" < "$W/bad.toml"
cli fc "$OV" freeze --store "$A" --contract "$W/bad.md" "$P"; want fc 0
cli rc "$OV" run -q --store "$A" --contract "$W/bad.md" "$P"; want rc 1
finish
