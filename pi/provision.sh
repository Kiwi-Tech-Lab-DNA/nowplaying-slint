#!/bin/sh
# Install the app on the Pi as its display and boot into it. Idempotent; run from the desktop after pi/build.sh:
#   pi/provision.sh [host]          (default: viz)
# Installs /usr/local/bin/nowplaying-slint + /etc/nowplaying/config.json (0600, owned by the ssh user = the bridge user: it holds the token),
# installs and enables np-slint.service, keeps np-bridge and np-splash, and disables (doesn't remove) the
# Chromium kiosk (np-kiosk, np-http).
# Rollback to the kiosk, one line:
#   ssh viz 'sudo systemctl disable --now np-slint && sudo systemctl enable --now np-http np-kiosk'
set -e
cd "$(dirname "$0")/.."
H=${1:-viz}
BIN=target/aarch64-unknown-linux-gnu/release/nowplaying-slint
[ -f "$BIN" ] || { echo "no $BIN: run pi/build.sh first"; exit 1; }
[ -f config.json ] || { echo "no config.json ({base, token})"; exit 1; }
# the Pi is shared with other agents: hold the lock (pi/locked.sh) while we restart services there
[ -n "$NP_LOCKED" ] || NP_LOCKED=1 exec pi/locked.sh pi/provision.sh "$@"

ssh "$H" 'rm -rf /tmp/np-slint && mkdir /tmp/np-slint'
scp -q "$BIN" config.json "$H":/tmp/np-slint/
ssh "$H" sudo sh -s <<'EOF'
set -e
install -D -m 755 /tmp/np-slint/nowplaying-slint /usr/local/bin/nowplaying-slint
# never overwrite a live config: it holds the appliance's prod token, which exists nowhere else (2026-10-10 a re-provision
# clobbered it with this repo's local-dev config). Only seeds a fresh Pi.
[ -e /etc/nowplaying/config.json ] || install -D -m 600 -o "${SUDO_USER:-root}" /tmp/np-slint/config.json /etc/nowplaying/config.json   # root (np-slint) + the bridge user (pushes it to Board 1)
rm -rf /tmp/np-slint
mkdir -p /var/lib/nowplaying-slint   # cwd: SIGUSR1 snapshots land in shots/ here
# Root for DRM master + evdev (no seat, no compositor). Ordered after the splash only: systemd-user-sessions pulls in
# network.target (NetworkManager), which cost ~4.5 s to first frame; the app shows "Warming up" and retries.
cat > /etc/systemd/system/np-slint.service <<'UNIT'
[Unit]
Description=Now-Playing display (Slint, straight on DRM/KMS)
After=np-splash.service
Conflicts=getty@tty1.service np-kiosk.service

[Service]
# one malloc arena per thread kept ~20 MB of freed image buffers resident (136 -> 115 MB RSS)
Environment=MALLOC_ARENA_MAX=2
# glibc's dynamic mmap threshold otherwise grows past the 1.5 MB plates, which then stay on the heap (117 -> 107 MB, +1 % CPU)
Environment=MALLOC_MMAP_THRESHOLD_=131072
# boot-tuning: keep the cold library load from competing with the rest of boot (first frame 16.1 -> 14.1 s)
Nice=-10
IOSchedulingClass=realtime
IOSchedulingPriority=0
ExecStart=/usr/local/bin/nowplaying-slint --config /etc/nowplaying/config.json
WorkingDirectory=/var/lib/nowplaying-slint
Restart=always
RestartSec=1

[Install]
WantedBy=multi-user.target
UNIT
# superseded by Nice/IO lines in the unit above (boot-tuning's old drop-in)
rm -f /etc/systemd/system/np-slint.service.d/10-np-tuning-priority.conf
rmdir /etc/systemd/system/np-slint.service.d 2>/dev/null || true
systemctl daemon-reload
systemctl disable --now np-kiosk.service np-http.service 2>/dev/null || true
systemctl enable np-slint.service np-bridge.service np-splash.service
systemctl restart np-slint.service
# read-only root (pi/harden.sh): what we just installed lives in the RAM overlay until it's copied down
command -v np-persist >/dev/null && np-persist /usr/local/bin/nowplaying-slint /etc/systemd/system
sleep 2
systemctl is-active np-slint.service np-bridge.service
EOF
echo "Provisioned $H. Logs: ssh $H journalctl -u np-slint -f"
