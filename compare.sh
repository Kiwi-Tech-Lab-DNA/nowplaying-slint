#!/bin/sh
# Side-by-side of every screen: headless Chromium on the real kiosk index.html (left) vs this app (right),
# both fed by the same fixture cloud (fixtures/ served as a static /api), written to ref/side-<name>.png.
# Usage: ./compare.sh [name...]   (default: all). Needs chromium, magick, ~/Code/nowplaying-pi, a release build.
# Actions run 2.5 s after load (Chrome) / once the app is up (NP_DO): now, recently, page:N, album:ID,
# busy (RE-CHECK busy state), toast:NAME:LEVEL, banner (mic offline); Builder (needs mock-bridge.py, not scened here):
# builder, scroll:N, focus:SEG, pick:SEG:I, load:I, del:I, save.
set -e
cd "$(dirname "$0")"
SCENES="boot     -           -
idle     np-idle     now
now      np-playing  -
long     np-long     -
busy     np-playing  busy
recently np-playing  recently
page2    np-playing  recently,page:1
badge    np-badge    recently
stopped  np-idle     -
empty    np-empty    -
album    np-playing  recently,album:1440783625
miss     np-playing  album:0000
mode     np-playing  toast:mode:3
gain     np-idle     toast:gain:180
banner   np-playing  banner"
W=$(mktemp -d); trap 'kill $SRV 2>/dev/null; rm -rf "$W"' EXIT
cp -r fixtures/api "$W/"
# the hook: run the hash's actions against the kiosk's own functions once the first poll has landed.
# ui-monospace -> the Pi's monospace (DejaVu Sans Mono), so the desktop render matches the Pi's kiosk.
sed -e 's#^render(); poll();#setTimeout(()=>{ for(const a of location.hash.slice(1).split(",").filter(Boolean)){ const [k,x,y]=a.split(":");\
  if(k==="now"||k==="recently") go(k); else if(k==="album") openAlbum(x); else if(k==="page"){ page=+x; lastKey=""; render(); }\
  else if(k==="busy"){ recheckBusy=true; lastKey=""; render(); } else if(k==="toast") showToast({name:x,level:+y});\
  else if(k==="banner"){ earSeen=true; lastBeat=-1e9; } } }, 2500);\
render(); poll();#' -e 's#ui-monospace,monospace#DejaVu Sans Mono#' ~/Code/nowplaying-pi/index.html > "$W/index.html"
(cd "$W" && exec python3 -m http.server 8765 >/dev/null 2>&1) & SRV=$!
mkdir -p ref shots
sleep 1
echo "$SCENES" | while read -r name fx act; do
  [ $# -gt 0 ] && ! echo " $* " | grep -q " $name " && continue
  base=http://localhost:8765/api; [ "$fx" = - ] && base=http://localhost:9/api
  [ "$fx" = - ] || cp fixtures/$fx.json "$W/api/nowplaying"
  [ "$act" = - ] && act=
  echo "window.NP_CONFIG={base:'$base',token:'x',pollMs:4000};" > "$W/config.js"
  printf '{"base":"%s","token":"x","bridge":"http://localhost:9"}' "$base" > "$W/np.json"
  # toasts hide after 1.8 s: shoot those 1 s after the action, everything else after the covers settle
  case $act in *toast*) b=3500 ;; *) b=8000 ;; esac
  chromium --headless=new --disable-gpu --hide-scrollbars --window-size=800,480 --virtual-time-budget=$b \
    --screenshot="$PWD/ref/chrome-$name.png" "http://localhost:8765/index.html#$act" 2>/dev/null
  rm -f shots/do.png
  SLINT_SCALE_FACTOR=1 NP_CONFIG="$W/np.json" NP_SHOT=shots NP_DO="${act:-none}" timeout 20 ./target/release/nowplaying-slint 2>shots/run.log || true
  magick shots/do.png -crop 800x480+0+0 +repage ref/slint-$name.png   # winit may hand us a bigger HiDPI surface
  magick ref/chrome-$name.png ref/slint-$name.png +append ref/side-$name.png
  echo "ref/side-$name.png"
done
