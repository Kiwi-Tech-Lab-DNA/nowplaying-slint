# Parity checklist: Slint app vs the kiosk (`~/Code/nowplaying-pi/index.html`)

`[x]` = verified (how, in brackets). `[ ]` = not done or not verified yet.
Evidence: `ref/side-<scene>.png` from `./compare.sh` (Chrome on the real index.html, left, vs the app, right, both fed
by `fixtures/`). Pi frames come from `pi/touchtest.py` and SIGUSR1 snapshots of the live `np-slint` service.

## Screens
- [x] Warming up (`idleScreenBoot`): glow, spinner, label, breathing subtitle [side-boot]
- [x] Idle / Listening: rings, EQ bars, wrapped subtitle [side-idle; Pi touch test]
- [x] Now Playing [side-now; Pi snapshot]
- [x] Now Playing with no `cover_url`: #1a1c22 box, no backdrop [side-long]
- [x] Title line-clamp 2 with "…" [side-long] (Slint workaround noted in `ui/app.slint`)
- [x] Tabular digits: clock, elapsed / total, toast meta, track numbers [side-now, side-album, side-mode] (`fonts/tnum.py`)
- [x] RE-CHECK pill: breathe dot; tap → spinner + "RE-CHECKING…" for 1.6 s, taps ignored while busy [side-busy; Pi tap on the live service]
- [x] RE-CHECK pill `backdrop-filter: blur(14px)` [side-busy]
- [x] Recently: mosaic, page dots, EQ badge on the playing tile [side-recently, side-page2, side-badge; Pi]
- [x] Recently empty: "Nothing recently played" [side-empty]
- [x] Recently strip, playing and idle variants [side-recently, side-stopped]
- [x] Strip and tile-badge `backdrop-filter` [side-badge]. Chrome blurs only inside the element's box, which for the
      strip is flat page background, so its frost is a no-op by construction
- [x] Album loading: tabs (neither selected) + "Loading…" (same code path as the kiosk; shown until `/album` answers)
- [x] Album: panel, cover + shadow, title, artist, mono "N TRACKS", rows (EQ on the playing track, highlight, HEARD ✓),
      scrolls [side-album; Pi touch test: tile tap, drag scroll]
- [x] Album miss (`200 {tracks:[]}`) and fetch error: "Tracklist unavailable", no "N TRACKS" [side-miss]

## Navigation / state
- [x] Poll `/nowplaying` every `pollMs`; keep the last frame on error (ported verbatim; poll errors are logged)
- [x] Auto-switch NOW → RECENTLY on the stop transition or a first idle poll; a manual tap onto NOW while idle stays
      [side-stopped; Pi touch test: strip tap while idle stays on Listening]
- [x] Tabs: NOW / RECENTLY, no transitions (the kiosk rebuilds the DOM) [Pi touch test]
- [x] Strip tap → NOW; tile tap → Album; back → RECENTLY [Pi touch test]
- [x] Album stays open across polls (the poll only auto-switches from NOW); leaving clears it; a late `/album` reply is
      dropped if you navigated away
- [x] Swipes (±40 px) page the mosaic, only on RECENTLY (including swipes that start on the tabs or strip); page
      clamps when `recent` shrinks [Pi touch test]
- [x] Progress by wall clock (250 ms tick); elapsed counts up without a duration [side-now, side-long]
- [x] Clock h:mm, 12 h, local time

## Bridge (`np-bridge`, :8081)
- [x] SSE `GET /events`, reconnects after 3 s [fake bridge on the desktop; live connection to the Pi's bridge (`ss`)]
- [x] Knob toast, bright / gain / mode variants, 1.8 s, fade restarts per event, frosted [side-mode, side-gain;
      fake-bridge run: bright 200 → 78 %]. Physical knob turn on viz confirmed by Doug 2026-10-07
- [x] Mode names: `/modes` at boot, 4 s throttle, forced past the end, re-render on change, fallback, "Look N"
      [fake bridge: level 20 of 15 → "Look 21", "21 / 15"]
- [x] Mic-offline banner: armed by the first heartbeat, after 3 s of silence, slides in, above the toast
      [side-banner; fake bridge: heartbeats stop → banner; Pi: live heartbeats → no banner]
- [x] RE-CHECK → `POST /recheck` [fake bridge logged the POST; Pi: busy state on tap]

## Builder (BUILDER tab; `docs/builder.md` §UI in nowplaying-project)
Desktop evidence: the app against `mock-bridge.py` (nowplaying-pi) and the fixture cloud, driven by `NP_DO`
(`builder, scroll:N, focus:SEG, pick:SEG:I, load:I, del:I, save`), the mock's frame log and snapshots.
- [x] Third tab BUILDER (`screen == 3`); Panel | Strip pickers from `library.json` (59 / 50 rows), audio-first then
      by name, note glyph on audio rows, 46px rows, focused column in accent [snapshot]
- [x] Row tap = focus + pick; header tap = focus; drag scrolls; the pick scrolls into view [snapshot: load:0 scrolled
      both columns to Mountain / Pixels]
- [x] Mode knob scrolls the focused column: SSE `delta` events → PREVIEW of the new row [mock: detents 1, 2, 3 →
      PREVIEW seg 0 slot 17 then slot 10: the first detent after a grab is swallowed, as bridge.py documents]
- [x] PREVIEW debounced 150 ms, one per changed segment [mock: `pick:0:4,pick:1:5` → exactly `0x07 [0,·]`, `0x07 [1,·]`]
- [x] Enter → `POST /grab on`; leave by tab tap → `off` [mock: `0x06 [1]` … `0x06 [0]` around `builder,…,now`].
      Startup sends `off` too, so a crashed session can't leave the knob dead
- [x] Presets column = the cycle in order; row tap loads both pickers (and previews); × per row, hidden when one is
      left [snapshots]
- [x] SAVE → `POST /preset`; "Saved: <name>" and the new row [mock: slot 171 "GEQ / Gravfreq"]; "SAVING…" while
      waiting for the ACK; 502 reason shown [mock reject: "Save failed: board rejected 0x08 arg 171"]; 409 on the last
      delete shown in full [snapshot]; status clears after 4 s
- [x] Toast labels come from the bridge's `GET /presets` (cycle order), refreshed after every save / delete; the
      cloud's `/modes` is gone
- [x] On the tab: no NOW/RECENTLY auto-switch (it only ever fires from NOW), mode toast suppressed; bright / gain
      toasts still show [snapshot: BRIGHTNESS 71 % over the Builder]
- [x] Pi (viz, spare 3B+ with a working UART TX, 2026-10-08): deployed, `pi/touchtest.py` Builder steps: tab by touch,
      row taps → `preview seg 0 slot 17` / `seg 1 slot 138` in the np-bridge journal, SAVE → `preset 171 saved:
      Equalizer LF / Popcorn audio` + "Saved: …" and the new row on screen, × → `preset 171 deleted`, NOW tab → `grab
      off` [Pi snapshots, journal]. A bridge save also showed up in Board 1's own `/presets.json` (slot 171) and
      `/npcycle.json` (`[170,171]`), and was gone after the delete
- [x] Found on the way: `PRESET_SAVE` ACKs in ~1.5 s on hardware; bridge.py's 1 s ACK wait made every save "fail"
      once and a save within 1 s of a preview 502 — ACK wait is 3 s now (nowplaying-pi `3405e06`)
- [x] Physical mode knob scrolls the focused column while grabbed. Doug built two presets on the real panel 2026-10-08
      (171 "DNA Spiral / Rainbow Runner", 172 "Burn / DJ Light"): 20 `delta` events on the SSE stream, 27 previews, both
      saves ACKed first time, Board 1's `/npcycle.json` = `[170,171,172]`
- [x] Catalog (docs/builder.md step 6): on start + every 10 min `PUT /api/library` (library.json) then `GET /api/catalog`
      → `/etc/nowplaying/catalog.json` (atomic); the pickers read the catalog's segment when non-empty, else the library;
      offline keeps the last cache [Pi 2026-10-08: catalog.json appeared on first boot after provisioning; dashboard
      unticked Puddle + Juggles and relabelled Nova → "Supernova": Builder by touch shows Supernova, neither unticked
      row, presets 170–172 still listed. Cloud killed + app restarted: `catalog sync: PUT library: Connection refused`,
      catalog.json untouched — but the app sits on "Warming up" until the first `/nowplaying` answers, so the tabs
      (and the Builder) are unreachable from a cold start with the cloud off: a step-7 blocker, see docs/builder.md]
- [x] Boot gate: 10 s without a `/nowplaying` answer → Listening with the tab bar (the poll keeps going; the first
      answer still does the idle → RECENTLY switch). compare.sh's boot scene shoots at 7 s, so it is unchanged
      [desktop, dead base URL: SIGUSR1 at 5 s = Warming up, at 13 s = Listening + tabs; Pi 2026-10-08, dead base URL:
      `first data frame: 10812 ms`, `catalog sync: … Connection refused`, catalog.json kept]

## Platform
- [x] Config via `--config` / `NP_CONFIG`; accepts `pollMs`; `bridge` URL [Pi unit uses `--config`]
- [x] No mouse pointer: linuxkms draws none for touch input (the panel is touch-only)
- [x] Dev knobs kept: `NP_SHOT` (dir mode for `measure.sh`, plus `NP_DO` for compare), `NP_FPS`, SIGUSR1, desktop winit build
- [x] `compare.sh` side-by-side for every screen (15 scenes)
- [x] `pi/provision.sh`: idempotent, holds the Pi lock, enables np-slint (After=np-splash only), keeps np-bridge /
      np-splash, disables np-kiosk / np-http, one-line rollback in README [run twice on viz]
- [x] Pi boots into the app [reboot by the boot-tuning agent at 22:56 came up in np-slint]
- [x] 57.7–60 fps through the touch test; warm start 1.2 s to first frame (cold-cache ~6 s: libLLVM/libgallium
      paging, see README Buildroot notes); RSS 115 MB / PSS 111 MB on Recently (POC 99 / 96 MB;
      `MALLOC_ARENA_MAX=2` in the unit took it down from 136 MB); CPU 32 % of one A53 core on Recently
