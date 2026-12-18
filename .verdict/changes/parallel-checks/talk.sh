#!/bin/sh
# talk.sh ME OTHER BARRIER: a check's output for output-attributed.sh.
# Waits (up to 3 s) until check OTHER has started too, so both print at the
# same time, then prints 20 lines on stdout, each in two writes 20 ms apart
# with a whole line on stderr written between them, then a 1000-character
# line, "ME-done", and a last line with no newline. BARRIER names a file that
# holds the folder the two checks meet in.
B=$(cat "$3")
touch "$B/$1"
i=0
while [ ! -e "$B/$2" ] && [ $i -lt 30 ]; do sleep 0.1; i=$((i + 1)); done
i=1
while [ $i -le 20 ]; do
  n=$(printf %03d "$i")
  printf '%s-%s-left~' "$1" "$n"
  printf '%s-%s-err\n' "$1" "$n" >&2
  sleep 0.02
  printf 'right\n'
  i=$((i + 1))
done
printf '%s-long-%s-end\n' "$1" "$(printf '%01000d' 0)"
printf '%s-done\n' "$1"
printf '%s-last-no-newline' "$1"
