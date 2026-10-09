#!/bin/sh
# Carve the data partition on a viz SD card, OFFLINE: card in the desktop's reader, nothing on it mounted.
#   sudo pi/split-card.sh /dev/sdX
# Shrinks p2 (rootfs) to 32 GiB and appends p3: 1 GiB ext4 labelled npdata (pi/harden.sh moves the user data there).
# The disk id is kept, so the PARTUUIDs in cmdline.txt/fstab still match. Image the card first; this rewrites p2.
set -e
D=$1
[ -b "$D" ] || { echo "usage: $0 /dev/sdX"; exit 1; }
P=$D; case $D in *[0-9]) P=${D}p ;; esac   # /dev/mmcblk0 -> /dev/mmcblk0p2
[ "$(blkid -s LABEL -o value "${P}2")" = rootfs ] || { echo "${P}2 isn't labelled rootfs: wrong disk?"; exit 1; }
[ -e "${P}3" ] && { echo "${P}3 already exists"; exit 1; }
[ "$(blockdev --getsize64 "${P}2")" -gt $((33 * 1024 * 1024 * 1024)) ] || { echo "${P}2 is under 33 GiB: not an expanded Imager card"; exit 1; }
grep -q "^$P" /proc/mounts && { echo "something on $D is mounted: unmount it"; exit 1; }

e2fsck -fy "${P}2"
resize2fs "${P}2" 30G               # under the new partition size, so the shrink can't cut the filesystem
echo ',32GiB' | sfdisk --no-reread -N 2 "$D"
echo ',1GiB,L' | sfdisk --no-reread --append "$D"
partprobe "$D" 2>/dev/null || blockdev --rereadpt "$D"
udevadm settle
# the re-read makes a desktop auto-mount the card again (sometimes twice over): unmount until nothing is left
while grep -q "^$P" /proc/mounts; do grep "^$P" /proc/mounts | cut -d' ' -f2 | xargs -n1 umount; done
e2fsck -fy "${P}2"
resize2fs "${P}2"                   # grow back to fill the 32 GiB partition
mkfs.ext4 -q -L npdata "${P}3"
sfdisk -l "$D"
