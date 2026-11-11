#!/bin/sh
# A git repository in an ancestor folder (dotfiles in ~) does not change how
# a project with its own repository is judged.
. "$(dirname "$0")/setup.sh"
H="$W/fakehome"; mkdir -p "$H/.local/bin"; git -C "$H" init -q
printf '#!/bin/sh\nexit 0\n' > "$H/.local/bin/mytool"; chmod +x "$H/.local/bin/mytool"
P="$H/Code/proj"; mkproj "$P" "mytool"; git -C "$P" add -A; git -C "$P" commit -qm c
export GIT_CEILING_DIRECTORIES="$W"
PATH="$H/.local/bin:$PATH" judge "$P"
[ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
printf '%s' "$OUT" | grep -q '.local/bin' && { echo "FAIL: the home folder's tools were treated as inside the judged files"; exit 1; }
echo "PASS"
