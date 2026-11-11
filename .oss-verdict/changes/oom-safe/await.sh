#!/bin/sh
# await.sh GO DONE SECS: a check of the bystander scenario (box.sh). Touches
# GO, then waits up to SECS seconds for DONE to appear: exits 0 if it did,
# else 1.
touch "$1"
i=0
while [ ! -e "$2" ] && [ "$i" -lt $(($3 * 10)) ]; do
  sleep 0.1
  i=$((i + 1))
done
[ -e "$2" ]
