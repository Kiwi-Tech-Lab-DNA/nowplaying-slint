#!/bin/sh
# Make the Pi safe to pull the power. Run from the desktop, once, after pi/split-card.sh gave the card its npdata p3:
#   pi/harden.sh [host]          (default: viz)
# - root becomes read-only under overlayroot (tmpfs upper): runtime writes land in RAM and vanish on reboot
# - the user data (/etc/nowplaying, NetworkManager's WiFi profiles) lives on p3, ext4 data=journal,commit=1:
#   a power cut keeps either the old or the new file, never a truncated one, and loses at most the last second
# - journal in RAM only; apt/man-db timers masked (with a RAM root they'd only fill it)
# - np-persist PATH... copies live files down to the read-only root (used by pi/provision.sh and the bridge deploy)
# Takes effect on the next reboot. Later root changes: np-persist, or overlayroot-chroot then reboot (it can't
# remount read-only after editing files in place). Escape hatch: add overlayroot=disabled to cmdline.txt (card in the desktop).
set -e
H=${1:-viz}
ssh "$H" sudo sh -s <<'EOF'
set -e
mountpoint -q /media/root-ro && { echo "already hardened (root is the RAM overlay): change it with sudo overlayroot-chroot"; exit 1; }
blkid -L npdata >/dev/null || { echo "no npdata partition: run pi/split-card.sh on the desktop first"; exit 1; }
DEBIAN_FRONTEND=noninteractive apt-get install -y -qq overlayroot

mkdir -p /data
grep -q npdata /etc/fstab || cat >> /etc/fstab <<'FSTAB'
LABEL=npdata  /data  ext4  defaults,noatime,data=journal,commit=1  0  2
/data/nowplaying  /etc/nowplaying  none  bind,x-systemd.requires-mounts-for=/data  0  0
/data/nm  /etc/NetworkManager/system-connections  none  bind,x-systemd.requires-mounts-for=/data  0  0
/data/timesync  /var/lib/systemd/timesync  none  bind,x-systemd.requires-mounts-for=/data  0  0
FSTAB
# FAT has no journal: mount the boot partition read-only (kernel/initramfs updates: mount -o remount,rw /boot/firmware)
sed -i 's|^\(\S*\s\+/boot/firmware\s\+vfat\s\+\)defaults,|\1ro,|' /etc/fstab
mountpoint -q /data || mount /data
# first run only: move today's files onto p3 (ownership kept: /etc/nowplaying is doug's, the bridge writes there)
[ -d /data/nowplaying ] || cp -a /etc/nowplaying /data/nowplaying
[ -d /data/nm ] || cp -a /etc/NetworkManager/system-connections /data/nm
[ -d /data/timesync ] || cp -a /var/lib/systemd/timesync /data/timesync   # the clock survives reboots (no RTC on a Pi)
mountpoint -q /etc/nowplaying || mount /etc/nowplaying
mountpoint -q /etc/NetworkManager/system-connections || mount /etc/NetworkManager/system-connections

rm -f /etc/systemd/journald.conf.d/persistent.conf
mkdir -p /etc/systemd/journald.conf.d
printf '[Journal]\nStorage=volatile\nRuntimeMaxUse=16M\n' > /etc/systemd/journald.conf.d/volatile.conf
systemctl mask apt-daily.timer apt-daily-upgrade.timer man-db.timer
# remount-fs only fails on the overlay root (it re-applies fstab options overlay refuses); nothing else for it to do
systemctl mask systemd-remount-fs.service

cat > /usr/local/sbin/np-persist <<'SH'
#!/bin/sh
# np-persist PATH...: copy live (RAM overlay) files down to the read-only root so they survive a reboot.
# Directories are mirrored (deletions too). No-op when overlayroot isn't active.
set -e
L=/media/root-ro
mountpoint -q $L || exit 0
mount -o remount,rw $L
# a replaced file's old inode stays cached by the overlay, and ext4 won't go read-only while a deleted inode is
# still referenced ("mount point is busy"): drop the dentry/inode cache first
trap 'sync; echo 2 > /proc/sys/vm/drop_caches; mount -o remount,ro $L || echo "np-persist: $L is still read-write!" >&2' EXIT
for p; do
  p=$(realpath "$p")
  mkdir -p "$L$(dirname "$p")"
  if [ -d "$p" ]; then rsync -a --delete "$p/" "$L$p/"; else rsync -a "$p" "$L$p"; fi
done
SH
chmod 755 /usr/local/sbin/np-persist

# recurse=0: overlay only /, so /data (and /boot/firmware) mount normally
echo 'overlayroot="tmpfs:recurse=0"' > /etc/overlayroot.local.conf
update-initramfs -u
lsinitramfs /boot/firmware/initramfs8 | grep -q scripts/init-bottom/overlayroot || { echo "overlayroot missing from initramfs8"; exit 1; }
echo "hardened: reboot to switch to the read-only root"
EOF
