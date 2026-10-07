# Parity checklist: Slint app vs the kiosk (`~/Code/nowplaying-pi/index.html`)

`[x]` = verified (how, in brackets). `[ ]` = not done or not verified yet.

## Screens
- [ ] Warming up (`idleScreenBoot`): radial glow at 50% 46%, 76px ring + spinning accent arc (1.4 s),
      "NOW PLAYING" label, "Warming up", breathing "Connecting to the cloud…" (2.4 s). Shown until the
      first `/nowplaying` lands, and matches `splash.rgb565.gz` so the hand-off from np-splash is seamless
- [ ] Idle / Listening (`idleScreen`: NOW selected, not playing): tabs, radial glow at 50% 38%, three
      expanding rings (2.8 s ease-out, staggered .9 s), four #adc2dd EQ bars (1.1 s), "Listening", wrapped
      subtitle (max-width 360, centred)
- [ ] Now Playing: blurred backdrop, gradient, cover + shadow, EQ + label, title, artist, album,
      progress bar + knob, elapsed / total (POC; re-verify after changes)
- [ ] Now Playing with no `cover_url`: #1a1c22 cover box, no backdrop (POC kept the previous cover)
- [ ] Title `-webkit-line-clamp: 2` with "…"
- [ ] Tabular digits (`tabular-nums`): clock, elapsed / total, toast meta, album track numbers
- [ ] RE-CHECK pill: breathe dot (1.8 s); tap → busy (spinner .7 s + "RE-CHECKING…") for 1.6 s, ignores taps while busy
- [ ] RE-CHECK pill `backdrop-filter: blur(14px)`
- [ ] Recently: 4×2 mosaic of 154 px tiles, page dots, EQ badge on the playing tile (`playing && id == track_id`)
- [ ] Recently empty: "Nothing recently played"
- [ ] Recently strip, playing (thumb, NOW PLAYING, "title — artist" ellipsised, EQ) / idle (LISTENING, "Nothing recognised yet")
- [ ] Strip `backdrop-filter: blur(16px)`, tile badge `backdrop-filter: blur(4px)`
- [ ] Album loading: tabs (neither selected) + centred "Loading…"
- [ ] Album: left panel (back "‹ RECENTLY PLAYED", 248 cover + shadow, title, artist, mono "N TRACKS"),
      track rows (number, or EQ on the playing track `apple_id == track_id`; highlighted row; HEARD ✓),
      list scrolls when it overflows
- [ ] Album miss (`200 {tracks:[]}`) and fetch error: "Tracklist unavailable" with the ⊖ icon, no "N TRACKS"

## Navigation / state (`poll` / `go` / `render`)
- [ ] Poll `/nowplaying` every `pollMs` (config, default 4000); keep the last frame on error
- [ ] Auto-switch NOW → RECENTLY only on the stop transition or a first idle poll (a manual tap onto NOW while idle stays)
- [ ] Tabs: NOW / RECENTLY; underline + colour (no transition: the kiosk rebuilds the DOM, so nothing animates)
- [ ] Strip tap → NOW; tile tap → Album (`GET /album/{id}`, frame shown immediately); back → RECENTLY
- [ ] Album stays open across polls; leaving it clears it
- [ ] Swipes (±40 px) page the mosaic, only on RECENTLY; page clamps when `recent` shrinks
- [ ] Progress interpolated by wall clock (250 ms tick); elapsed counts up when duration is unknown, bar needs a duration
- [ ] Clock h:mm, 12 h, local time

## Bridge (`np-bridge`, :8081)
- [ ] SSE `GET /events`, auto-reconnect on drop
- [ ] Knob toast: bright / gain → icon, label, %, bar; mode → icon, name, dots, "n / N";
      1.8 s auto-hide; the .18 s fade-in restarts on every event; `backdrop-filter: blur(20px)`
- [ ] Mode names: `/modes` at boot, throttled 4 s on mode turns, forced when level ≥ count, toast re-rendered
      if names changed; fallback list when unavailable; "Look N" past the end
- [ ] Mic-offline banner: armed by the first heartbeat, shown after 3 s without one, slides in (.3 s), above the toast
- [ ] RE-CHECK → `POST /recheck` (fire-and-forget)

## Platform
- [ ] Config path via `NP_CONFIG` env or `--config`; accepts the kiosk's `pollMs`; bridge URL configurable
- [ ] No mouse pointer drawn
- [ ] Dev knobs kept: `NP_SHOT`, `NP_FPS`, `SIGUSR1` snapshots, desktop winit build
- [ ] `compare.sh` side-by-side for every screen
- [ ] `pi/provision.sh`: idempotent install, enables np-slint, keeps np-bridge / np-splash, disables np-kiosk / np-http, one-line rollback
- [ ] Pi boots into the app; 60 fps, ~1 s start, RSS noted
