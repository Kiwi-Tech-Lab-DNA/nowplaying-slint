# nowplaying-slint

The Now-Playing **display app** for the Board-2 Pi: a native Rust + [Slint](https://slint.dev) port of the
Chromium kiosk (`~/Code/nowplaying-pi/index.html`) at feature parity. It runs straight on DRM/KMS + libinput
(Slint `linuxkms` backend, femtovg GLES2 on Mesa vc4): no compositor, no browser, about 1 s to first frame.

- **Screens:** Warming up, Listening (idle), Now Playing, Recently (paged mosaic), Album (tile tap), Builder.
- **Cloud:** polls `GET /nowplaying`; `GET /album/{id}`, with a bearer token.
- **Bridge:** consumes `np-bridge` (`bridge.py` in nowplaying-pi, :8081): SSE knob toasts and the mic-offline
  banner from heartbeats, RE-CHECK → `POST /recheck`, and the Builder (`docs/builder.md` in nowplaying-project):
  `GET /presets` (also the mode toast's labels, no cloud), `POST /preset`, `DELETE /preset/N`, `POST /preview`,
  `POST /grab`; the mode knob's `delta` events scroll the focused picker while the tab holds the grab.
- Parity checklist and what's verified: [`STATUS.md`](STATUS.md). POC measurements and traps: [`RESULTS.md`](RESULTS.md).

## Layout
- `ui/app.slint`: the whole UI. Coordinates come from the kiosk's CSS box model.
- `src/main.rs`: networking, image work (cover resize, backdrop blur, pre-rendered shadows, the frosted
  plates that stand in for `backdrop-filter`), and the kiosk's state logic (`poll`/`go`/`render`).
- `fonts/`: Montserrat (OFL), a tabular-digit variant (`tnum.py`), and DejaVu Sans Mono (the Pi's monospace).
- `fixtures/`: cloud responses used by `compare.sh`.

## Config
JSON: `{"base": "http://<cloud>:8000/api", "token": "…", "pollMs": 4000, "bridge": "http://127.0.0.1:8081",
"library": "/etc/nowplaying/library.json", "catalog": "/etc/nowplaying/catalog.json"}` (`pollMs`, `bridge`, `library`
and `catalog` are optional; `library` is Board 1's mode list, `catalog` the cloud's curated subset of it — the Builder's
pickers come from the catalog where it has a segment, else the library. `pi/provision.sh` ships `config.json` to the Pi
as is, so keep a desktop override in a separate file via `NP_CONFIG`).

Catalog sync: on start and every 10 min the app `PUT`s `library.json` to `{base}/library` and caches `GET {base}/catalog`
as `catalog.json` (atomic write; the pickers refresh). Offline = the last cache, or the whole library if never synced. The path comes from `--config PATH`, else `$NP_CONFIG`, else `./config.json`.
`config.json` is gitignored: **never commit the token.**

## Build and run on the desktop
```sh
cargo run --release              # winit window, reads ./config.json
./compare.sh [scene…]            # Chrome kiosk vs this app on the fixture cloud -> ref/side-<scene>.png
```
Builder without hardware: `python3 ~/Code/nowplaying-pi/mock-bridge.py` (bridge.py on a mock Board 1, :8081; stdin
lines fake knob detents) and a config with `"library": "~/Code/WLED-MM/board1-config/library.json"` spelled out.
Dev knobs: `NP_FPS=1` logs fps. `NP_SHOT=dir` snapshots now/recently (`pi/measure.sh`). `NP_SHOT=dir NP_DO=actions`
runs `compare.sh`'s actions and snapshots `dir/do.png`. `SIGUSR1` saves `shots/<ms>.png` in the working directory.

## Deploy to the Pi (`viz`)
```sh
pi/build.sh sync      # once: rsync a sysroot from the Pi (needs the -dev packages there, see pi/build.sh)
pi/build.sh           # cross-build target/aarch64-unknown-linux-gnu/release/nowplaying-slint
pi/provision.sh       # install + enable np-slint and restart it (idempotent)
```
`provision.sh` installs `/usr/local/bin/nowplaying-slint` and `/etc/nowplaying/config.json` (root, 0600) and
writes `np-slint.service` (root, for DRM master + evdev; ordered after `np-splash` only, no network wait).
It enables `np-slint`, `np-bridge` and `np-splash`, and disables (doesn't remove) `np-kiosk` and `np-http`.
The Pi is shared with other agents: `provision.sh` holds `~/Code/nowplaying-native-poc/.pi-lock`. Use
`pi/locked.sh <cmd>` for any other restart or reboot.

**Roll back to the Chromium kiosk** (one line):
```sh
ssh viz 'sudo systemctl disable --now np-slint && sudo systemctl enable --now np-http np-kiosk'
```

Logs: `ssh viz journalctl -u np-slint -f`. Touch test on the Pi: `pi/touchtest.py`. Measurement: `pi/measure.sh`.

## Buildroot notes
Runtime needs only the kernel, Mesa (GLES2/EGL/GBM), libinput, libudev, xkbcommon and fontconfig/freetype. Fonts
and UI are compiled in. No python, except `bridge.py` for now. About 5 s of a cold-cache start is the dynamic
linker paging in libgallium + libLLVM from the SD card. Build Mesa with only the vc4 gallium driver and without
LLVM/llvmpipe/X11. `FEATURE=pi-sw pi/build.sh` builds a CPU-rendered variant that needs no Mesa (see RESULTS.md).
