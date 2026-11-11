#!/bin/sh
# box-stamp.sh ID SECS: a check of the default-jobs scenarios (box.sh). Appends
# "ID start TIME" to the log that /tmp/w/log-target names, sleeps SECS, then
# appends "ID end TIME" (TIME in seconds since the epoch).
L=$(cat /tmp/w/log-target)
echo "$1 start $(date +%s.%N)" >> "$L"
sleep "$2"
echo "$1 end $(date +%s.%N)" >> "$L"
