#!/bin/sh
# Ingest the fixture (so the cloud is "playing"), capture the Chrome kiosk and this app at 800x480,
# and write side-by-side PNGs to ref/. Needs: chromium, magick, config.json, ~/Code/nowplaying-pi.
set -e
cd "$(dirname "$0")"
TOK=$(jq -r .token config.json); BASE=$(jq -r .base config.json)
curl -s -H "Authorization: Bearer $TOK" -F file=@$HOME/Code/nowplaying-cloud/tests/fixtures/today.wav "$BASE/ingest"; echo
W=$(mktemp -d); cp ~/Code/nowplaying-pi/index.html ~/Code/nowplaying-pi/config.js "$W"/
# hook: #recently switches screen once the first poll has landed
sed -i 's#^render(); poll();#setTimeout(()=>{ if(location.hash==="\#recently") go("recently"); }, 2500);\nrender(); poll();#' "$W/index.html"
(cd "$W" && exec python3 -m http.server 8765 >/dev/null 2>&1) & SRV=$!
sleep 1
mkdir -p ref shots
for s in now recently; do
  chromium --headless=new --disable-gpu --hide-scrollbars --window-size=800,480 --virtual-time-budget=20000 \
    --screenshot="$PWD/ref/chrome-$s.png" "http://localhost:8765/index.html#$s" 2>/dev/null
done
kill $SRV 2>/dev/null || true
SLINT_SCALE_FACTOR=1 NP_SHOT=shots timeout 16 ./target/release/nowplaying-slint 2>shots/run.log || true
for s in now recently; do
  magick shots/$s.png -crop 800x480+0+0 +repage ref/slint-$s.png   # winit may hand us a bigger HiDPI surface
  magick ref/chrome-$s.png ref/slint-$s.png +append ref/side-$s.png
done
