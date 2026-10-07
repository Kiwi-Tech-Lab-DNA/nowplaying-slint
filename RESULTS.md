# Slint (Rust) native-display POC: results

Slint 1.18.1 + Rust. On the Pi it uses the `linuxkms` backend (no seat, straight on DRM/KMS + libinput,
no compositor and no cage) with the **femtovg GLES2 renderer on Mesa vc4**. On the desktop it uses winit.
Measured on the Pi 3B (`viz`, trixie arm64, 800×480 HDMI touch), with the kiosk stopped.

## Verdict
- **Zero 2 W: yes, with room to spare.** ~1 s to first frame, 60 fps steady, 18–28 % of one A53 core,
  ~92 MB PSS (≈60 MB of it is clean mapped code: Mesa/LLVM and the binary), +27 MB CMA for GPU buffers.
  The system loses ~60 MB of MemAvailable while it runs, so it fits in 512 MB easily.
- **Original Zero (ARMv6, 1 core): probably, but not at 60 fps with the always-on animations.** Rust has an
  ARMv6 target (`arm-unknown-linux-gnueabihf`) and the Zero has the same VC4 GPU and Mesa vc4 driver, so the
  GL path should work as-is. But the ARM1176 is several times slower than one A53. The continuously animated
  EQ bars and "breathe" dot (18–28 % of an A53 core at 60 fps) could take most of its single core. Cap the
  frame rate or make those animations static there. Not built or tested.

## Numbers (Pi 3B)
| | Now Playing | Recently Played |
|---|---|---|
| CPU (5 s avg) | 18–19 % of one core | 27–28 % of one core |
| RSS / PSS | 95–96 / 92–93 MB | 99–101 / 96–98 MB |
| fps (`NP_FPS=1`) | 60.0 steady | 60.0 steady |

- **Cold start, launch → first frame: 0.98–1.10 s** over 4 runs. Almost all of it is EGL/Mesa init:
  the software-renderer build creates its window in 68 ms. **Launch → first frame with cloud data: 1.1–1.5 s.**
- **Power-on → first frame: estimated, not measured.** I didn't reboot into the app, because that would
  mean modifying or disabling the kiosk unit. In this boot, `np-kiosk.service` started 22.7 s after kernel
  start. A unit for this app in the same slot would show its first frame at about **24 s** (kernel-relative,
  plus a few seconds of firmware). Chromium needs about 25 s more after that. It could start earlier
  because it doesn't wait for `np-http`.
- **Smoothness:** steady 60 fps. Tab switches, swipe paging and the 250 ms progress updates never drop
  below ~57 fps (one-second buckets in the touch-test log). No visible jank.
- **System memory with the app running:** MemAvailable 734 → 676 MB and CmaFree 221 → 194 MB. Inside the
  process: Private_Clean 58 MB (mapped code), Private_Dirty 32 MB (heap, images, GL).
- **Size on disk:** a **15 MB** static-Rust binary (stripped; fonts and the UI compiled in) plus runtime
  libraries. Already on this image: libinput, libgbm1, libxkbcommon, libudev, fontconfig and freetype
  (≈3 MB together), and the **Mesa GL stack: mesa-libgallium 50 MB + libllvm19 120 MB** + EGL/GLES ≈1 MB.
  A Lite image without Mesa needs ~170 MB more for the GL build. The `pi-sw` build needs no Mesa at all
  (see below).

### Software-renderer variant (`FEATURE=pi-sw pi/build.sh`)
Same code with Slint's CPU renderer on KMS dumb buffers. It needs no Mesa or LLVM, creates its window in
68 ms and uses **20–22 MB RSS**. But it **pegs one core (99 %)** with the always-on animations, and it
**doesn't clip rounded corners** (cover and tiles render square). Screenshots: `ref/pi-sw-*.png`. It's a
fallback for a tiny image, not the recommendation.

## Visual fidelity
Side by side, Chrome kiosk (left) vs this app:
- desktop: `ref/side-now.png`, `ref/side-recently.png`
- **on the Pi** (frames read back from the GPU via `take_snapshot`): `ref/side-pi-now.png`, `ref/side-pi-recently.png`
- touch navigation on the Pi, six steps: `ref/touch-steps.png` (individual frames in `ref/touch/`)

Layout matches to about 1 px: the coordinates were derived from the kiosk's CSS box model. It uses the same
Montserrat 500/600/700 (bundled TTFs, OFL), the same colours (oklch converted to sRGB), and Chrome-equivalent
letter-spacing and line heights (Slint's `line-height-factor` is relative to the font's natural 1.219em).

Gaps, honestly:
- **Backdrop blur:** `blur(64px) saturate(1.3) scale(1.4)` is done in Rust once per cover. It's a 1/8-scale
  gaussian over a transparent-padded canvas, with the CSS saturate matrix, composited on `#0a0b0e`. It looks
  indistinguishable from Chrome. The dark gradient over it is a native Slint gradient.
- **`backdrop-filter` (RE-CHECK pill, bottom strip): not implemented.** Both use their translucent fill
  only. The strip is 92 % opaque, so you can't tell. The pill differs slightly where it overlaps the
  cover's corner.
- **Box shadows** (cover, progress knob, clock-dot glow) are **pre-rendered images**. femtovg's GPU gaussian
  filter, which Slint's `drop-shadow-*` uses, **misrenders on VC4**: no shadow, plus a hard seam under the
  cover. The pre-rendered version matches Chrome.
- **`font-variant-numeric: tabular-nums` isn't available,** so the clock and times use proportional digits
  (the clock sits ~4 px further right).
- **Title `-webkit-line-clamp: 2`:** clips after 2 lines with no "…". Slint's wrap + elide collapsed the
  title to one line.
- **Font rasterisation:** femtovg's glyph AA is a hair lighter than Chrome/Skia, visible only zoomed in.
- **Image scaling:** covers are resized to their exact on-screen size with Lanczos3 on the CPU (340, 154,
  44 px), so they look as sharp as Chrome or sharper.
- **EQ / breathe animations** use a cosine curve instead of CSS `ease-in-out` keyframes. Same period and
  stagger. Hard to tell apart.
- Out of scope, as the brief says: tapping a tile does nothing (no Album screen), the idle "Listening" and
  "Warming up" screens are plain text, no toasts, banner or UART.

Behaviour ported from the kiosk: polls `/nowplaying` every 4 s, interpolates progress from `position_s` by
wall clock on a 250 ms tick, switches to Recently when playback stops (or the first poll is idle), and pages
the mosaic with ±40 px swipes. Tabs and the bottom strip navigate. Tiles load lazily per page, and the next
page is prefetched.

## Lines of code and how painful it was
- `ui/app.slint` 523 lines, `src/main.rs` 377 (network, image and blur work, state), plus ~120 lines of
  scripts (`pi/build.sh`, `pi/measure.sh`, `pi/touchtest.py`, `compare.sh`).
- **Pain: low to moderate.** The UI took one pass. Absolute positioning taken from the CSS gave a
  near-pixel match on the first screenshot. The fights were:
  1. Elements with no x/y are *centred* in their parent, which put the tab bar mid-screen.
  2. wrap + elide.
  3. femtovg's blur on VC4.
  4. Cross-compiling without Docker (no `docker` group). Solved with rustup's aarch64 std + clang/lld +
     a filtered sysroot rsynced from the Pi.

  Iteration is fast: about 7 s incremental cross-build, and `compare.sh` regenerates both
  side-by-sides in about 40 s.

## How to run
- `config.json` (gitignored): `{"base":"http://192.168.1.186:8000/api","token":"…"}`. Override the path with `NP_CONFIG`.
- Desktop: `cargo run --release`. `./compare.sh` ingests the fixture, captures Chrome and this app, and writes `ref/side-*.png`.
- Pi: `pi/build.sh sync` once (after `apt install libinput-dev libgbm-dev libudev-dev libxkbcommon-dev
  libfontconfig-dev` on the Pi), then `pi/build.sh`. Copy the binary and `config.json` to `~/poc/slint/`.
  With the kiosk stopped, run `sudo ./nowplaying-slint`, or `sudo ./measure.sh` / `sudo python3 touchtest.py`.
  It needs root, or the `video` + `input` groups, for DRM master and evdev.
- Env: `NP_FPS=1` logs fps. `NP_SHOT=dir` snapshots both screens. `SIGUSR1` snapshots to `shots/<ms>.png`.
- No systemd unit was added on the Pi.
