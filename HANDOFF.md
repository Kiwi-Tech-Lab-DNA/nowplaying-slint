# Handoff: nowplaying-slint (production app)

## State
Everything in BRIEF.md scope is done and verified. `APP DONE` was printed. viz boots into `np-slint`.
- What's verified and how: `STATUS.md` (parity checklist, all ticked with evidence).
- Build, deploy, rollback and Buildroot notes: `README.md`. POC history and measurements: `RESULTS.md`.
- Commits on `master`, newest first: 0c9c349 (unit priority), ef6d736 (STATUS), ae28e3e (provision/README),
  857de11 (backdrop-filter), 2e5b403 (all screens), b47fbb1 (checklist).

## Open items
1. Done: viz re-provisioned (c07680f), boot-tuning's drop-in removed by provision.sh, cold boot verified (first frame 5.9 s after main, data at 14.4 s).
2. **Knob toast not seen with a physical knob turn.** It was verified with a fake SSE bridge on the desktop, and the
   app holds a live connection to the Pi's bridge. Doug can turn a knob to confirm.
3. Done: no real regression. On today's data the POC measures 137 MB / 28 % on Recently, prod 117 MB / 28 %. `MALLOC_MMAP_THRESHOLD_` in the unit takes it to 107 MB.

## Traps
- **The Pi is shared** (the boot-tuning session, tmux pane 7.2). Wrap every restart or reboot on viz in `pi/locked.sh <cmd>`.
  Never hand-roll `mkdir lock; ...; rm -rf lock`: a failed mkdir once deleted the other agent's lock. Tell
  boot-tuning (SendMessage `boot-tuning`) before re-provisioning. It may reboot viz at any time.
- Slint: elements and components without explicit width/height get centred (or 0-wide). Give screens and Glass explicit geometry.
- Slint 1.18 wrap+elide drops a first line whose glyph box pokes above the box: the title uses a leading `"\n"`, shifted up one line.
- `NP_DO` + `NP_SHOT` quits after 7 s. Use plain SIGUSR1 snapshots for longer runs.
- Chrome's headless screenshot timing is flaky for toast and banner scenes (fades caught mid-way). Rerun one scene: `./compare.sh <name>`.
- Never commit `config.json` (token). The Pi's copy is `/etc/nowplaying/config.json` (0600).

## Handy
- Fake bridge for desktop toast and banner tests: a ~20-line Python SSE server on :8099, set via `"bridge"` in the config.
  Pattern: the bridge.py event shapes `{"type":"knob","name":"bright|gain|mode","level":N}` / `{"type":"heartbeat"}`.
- Tap the live Pi app: create a uinput touchscreen (see `pi/touchtest.py`). libinput hotplugs it, then SIGUSR1 the pid;
  shots land in `/var/lib/nowplaying-slint/shots/`.

## Suggested skills
- `run`: launch and screenshot the app on the desktop.
- `diagnose`: if a regression or crash shows up on the Pi (`journalctl -u np-slint`).
- `commit`: for small verified slices straight to `master`.
