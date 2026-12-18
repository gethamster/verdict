#!/bin/sh
# A clean clone whose own attributes fix line endings (eol=crlf, as Gradle
# and .NET repos do) is accepted with no limitation.
. "$(dirname "$0")/setup.sh"
P="$W/p"; mkproj "$P" "true"
printf '*.bat text eol=crlf\n' > "$P/.gitattributes"; printf '@echo off\nexit 0\n' > "$P/gradlew.bat"
git -C "$P" add -A; git -C "$P" commit -qm c
git clone -q "$P" "$W/co"
judge "$W/co"
[ "$RC" = 0 ] || { echo "FAIL: refused (exit $RC)"; exit 1; }
printf '%s' "$OUT" | tr -d '\n ' | grep -q '"limitations":\[\]' || { printf '%s' "$OUT" | grep -A4 '"limitations"'; echo "FAIL: a clean clone got a limitation"; exit 1; }
echo "PASS"
