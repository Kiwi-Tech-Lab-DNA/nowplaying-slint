#!/bin/sh
# Run on the Pi (kiosk stopped): launches the app, snapshots both screens (NP_SHOT), and prints
# first-frame time, RSS/PSS and CPU on each screen. Usage: sudo ./measure.sh [binary]  (from ~/poc/slint)
cd "$(dirname "$0")"
mkdir -p shots
L=$(date +%s%3N)
NP_FPS=1 NP_SHOT=shots ./${1:-nowplaying-slint} > shots/run.log 2>&1 &
P=$!
mem() { awk '/^Rss|^Pss:/{printf "%s %d MB  ", $1, $2/1024}' /proc/$P/smaps_rollup; echo; }
cpu() { a=$(awk '{print $14+$15}' /proc/$P/stat); sleep $1; b=$(awk '{print $14+$15}' /proc/$P/stat); echo "cpu $(( (b-a) * 100 / ($1 * $(getconf CLK_TCK)) ))% of one core"; }
sleep 3; echo "-- now (t=3..8s)"; cpu 5; mem      # NP_SHOT: now at 9s, recently from 9s, shot at 13s
sleep 5; echo "-- recently (t=13..18s)"; cpu 5; mem
kill $P; wait $P 2>/dev/null
F=$(sed -n 's/.*epoch \([0-9]*\).*/\1/p' shots/run.log)
echo "launch -> first frame: $((F - L)) ms"
grep -E "first|shot|rror" shots/run.log
grep fps shots/run.log | sort | uniq -c | sort -rn | head -3
