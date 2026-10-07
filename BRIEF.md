# nowplaying-slint — build brief

This repo started as the Slint POC (history kept; read `RESULTS.md` for what exists and the
traps already hit). Doug picked Slint to **replace the Chromium kiosk** as the Board-2 display.
Your job: turn the POC into the **full production app** at feature parity with the kiosk.
A later step ports it to a Buildroot image, so keep it Buildroot-friendly (see below).

## Scope: everything the kiosk does
The reference is `~/Code/nowplaying-pi/index.html` (read all of it) plus `bridge.py` and
`provision.sh` there. Port every behaviour, not just the looks:
- **Screens:** Warming-up/boot (`idleScreenBoot`), Idle/"Listening" (with its animation),
  Now Playing, Recently (mosaic, paging), and **Album** (tile tap → `GET /album/{id}`,
  including the miss path that returns `200 {tracks:[]}`).
- **Navigation and state logic** exactly as `poll()`/`go()`/`render()` do it: auto-switching on
  play/stop, tabs, strip, swipes.
- **Bridge integration:** knob toasts from the SSE stream `GET :8081/events` (name +
  `level N`/`press`, 1.8 s), RE-CHECK → `POST :8081/recheck` with the busy state, and the mode
  names (`/api/modes`, `loadModeNames`). Keep `bridge.py`/`np-bridge.service` as they are
  and consume them. Don't reimplement serial in Rust (that's a later option).
- Anything else the kiosk has that the POC dropped. List it in a parity checklist in
  `STATUS.md` and tick items off as they're verified.

**Fidelity bar:** side-by-side against headless Chromium on the real `index.html` for **every
screen** (extend `compare.sh`). Fix the POC's known gaps: tabular digits (clock and times),
title line-clamp with "…", and the RE-CHECK pill/strip `backdrop-filter`.

## Deployment (production, on the Pi)
- `ssh viz` (Pi 3B, Debian 13 arm64, 800×480 HDMI touch, passwordless sudo). Cross-build with
  `pi/build.sh` (`pi/build.sh sync` refreshes the sysroot).
- The Pi **currently boots a temporary unit**, `np-slint.service`, which runs
  `/home/doug/poc/slint/nowplaying-slint`. `np-kiosk` is disabled but installed. Replace this
  with a proper `pi/provision.sh` in this repo. It must be idempotent: install the binary + config to
  a fixed path, install and enable `np-slint.service`, keep `np-bridge` and `np-splash`, and
  disable `np-kiosk`/`np-http`. It must also have a documented one-line rollback to the kiosk.
  Don't uninstall the kiosk.
- The Pi is yours: no other agent uses it now. Leave it **booting into your app** when you're done.
- The cloud runs on the desktop at `http://192.168.1.186:8000/api` (don't restart it). The
  token is in gitignored `config.json`. **Never commit the token.** You can drive state through
  tinker or the `today.wav` ingest. See `~/Code/nowplaying-cloud` and the umbrella memory
  notes in `~/Code/nowplaying-project/docs`.

## Constraints
- Primary target is the **Pi Zero 2 W** (512 MB, VC4). Keep 60 fps and a ~1 s start. Note
  RSS when you add features.
- **Buildroot-friendly:** no runtime dependency beyond the kernel, Mesa/GLES, libinput, libudev,
  xkbcommon and fontconfig/freetype. No Debian-only paths, no python in the app's critical path
  (the bridge is the one exception, for now). Config file location set by env/flag.
- Keep the POC dev knobs (`NP_SHOT`, `NP_FPS`, fixtures) and the desktop winit build working.
- Commit straight to `master` in small, verified slices. Keep `README.md` current: what the app
  is, how to build, how to deploy, how to roll back.

## Context hygiene
When your context nears **~230k tokens**, or your pane gets a message asking for a handoff:
use the `handoff` skill to write `HANDOFF.md` (state, what's verified, what's next, traps),
commit, print the exact line `HANDOFF READY`, and stop. A fresh session continues from it.
When everything in scope is done and verified on the Pi, print the exact line `APP DONE`.
