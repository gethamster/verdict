#!/usr/bin/env bash
# Rename the service from its current prefix to <new-name> in place.
#   scripts/rename.sh oss-verdict           # current prefix read from .service-name
# Rewrites kebab (oss-verdict), snake (oss_verdict), SCREAMING (OSS_VERDICT) and
# Camel (OssVerdict) forms in file contents, then renames paths. Lines that
# contain the marker "rename:keep" are left untouched (historical references).
set -euo pipefail
new="${1:?usage: scripts/rename.sh <new-name> (kebab-case, e.g. oss-verdict)}"
[[ "$new" =~ ^[a-z][a-z0-9]*(-[a-z0-9]+)+$ ]] || { echo "name must be kebab-case with at least one dash: $new" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
old="$(cat .service-name)"
[[ "$old" != "$new" ]] || { echo "already named $new"; exit 0; }

forms() { # kebab -> "kebab snake SCREAMING Camel"
  local k="$1" s u c=""
  s="${k//-/_}"; u="$(tr '[:lower:]' '[:upper:]' <<<"$s")"
  IFS=- read -ra parts <<<"$k"; for p in "${parts[@]}"; do c+="${p^}"; done
  echo "$k $s $u $c"
}
read -r ok os ou oc <<<"$(forms "$old")"
read -r nk ns nu nc <<<"$(forms "$new")"

mapfile -d '' files < <(find . -type f -not -path './target/*' -not -path './.git/*' -print0)
for f in "${files[@]}"; do
  grep -Iq . "$f" 2>/dev/null || continue   # skip binary / empty
  grep -qE "$ok|$os|$ou|$oc" "$f" || continue
  OK="$ok" OS="$os" OU="$ou" OC="$oc" NK="$nk" NS="$ns" NU="$nu" NC="$nc" \
    perl -i -pe 'next if /rename:keep/; s/\Q$ENV{OK}\E/$ENV{NK}/g; s/\Q$ENV{OS}\E/$ENV{NS}/g; s/\Q$ENV{OU}\E/$ENV{NU}/g; s/\Q$ENV{OC}\E/$ENV{NC}/g' "$f"
done

# Rename paths deepest first.
while IFS= read -r -d '' p; do
  b="$(basename "$p")"; nb="${b//$ok/$nk}"; nb="${nb//$os/$ns}"
  [[ "$b" == "$nb" ]] || mv "$p" "$(dirname "$p")/$nb"
done < <(find . -depth \( -name "*$ok*" -o -name "*$os*" \) -not -path './target*' -not -path './.git/*' -print0)

echo "$new" > .service-name
rm -f Cargo.lock.bak
echo "renamed $old -> $new. Next: cargo build, then regenerate contract/MANIFEST.sha256 (scripts/verify-contract.sh --update) with maintainer approval."
