#!/bin/sh
# stamp.sh ID SECS LOG: a check that appends "ID start T" to LOG, sleeps SECS,
# then appends "ID end T" (T in seconds since the epoch, from python3).
now() { python3 -I -c 'import time; print("%.3f" % time.time())'; }
echo "$1 start $(now)" >> "$3"
sleep "$2"
echo "$1 end $(now)" >> "$3"
