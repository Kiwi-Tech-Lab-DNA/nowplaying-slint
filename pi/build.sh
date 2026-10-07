#!/bin/sh
# Cross-compile the Pi binary (linuxkms + femtovg, no winit) with rustup's aarch64 std + clang/lld
# against a sysroot rsynced from the Pi (`pi/build.sh sync` once, after the -dev packages are installed there:
#   sudo apt install libinput-dev libgbm-dev libudev-dev libxkbcommon-dev libfontconfig-dev).
# Output: target/aarch64-unknown-linux-gnu/release/nowplaying-slint
set -e
cd "$(dirname "$0")/.."
SR=$PWD/pi/sysroot
if [ "$1" = sync ]; then
  mkdir -p "$SR/usr/lib" "$SR/usr/share"
  for d in usr/include usr/lib/aarch64-linux-gnu usr/lib/gcc usr/share/pkgconfig; do
    # only what a link needs: headers, .so/.a/.o, pkgconfig
    rsync -a --delete --prune-empty-dirs --exclude "dri/" --exclude "libLLVM*" --exclude "libWPE*" --exclude "libgallium*" \
      --exclude "libvulkan*" --exclude "libicu*" --exclude "libz3*" --include "*/" --include "*.h" --include "*.so*" --include "*.a" \
      --include "*.o" --include "*.pc" --include "*.hpp" --exclude "*" viz:/$d/ "$SR/$d/"
  done
  ln -sfn usr/lib "$SR/lib"
  ln -sfn aarch64-linux-gnu/ld-linux-aarch64.so.1 "$SR/usr/lib/ld-linux-aarch64.so.1"
  # absolute symlinks (libfoo.so -> /lib/...) must point inside the sysroot
  find "$SR" -type l -lname '/*' | while read -r l; do ln -sfn "$SR$(readlink "$l")" "$l"; done
  exit 0
fi
export PATH=$HOME/.cargo/bin:$PATH   # rustup toolchain (has the aarch64 std), not the system rustc
F="--target=aarch64-linux-gnu --sysroot=$SR"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=clang
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=--target=aarch64-linux-gnu -C link-arg=--sysroot=$SR -C link-arg=-fuse-ld=lld -C target-cpu=cortex-a53"
export CC_aarch64_unknown_linux_gnu=clang CFLAGS_aarch64_unknown_linux_gnu="$F"
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_SYSROOT_DIR=$SR PKG_CONFIG_LIBDIR=$SR/usr/lib/aarch64-linux-gnu/pkgconfig:$SR/usr/share/pkgconfig
# FEATURE=pi-sw pi/build.sh for the software-renderer build (no Mesa); its binary is copied to *-sw
cargo build --release --no-default-features --features "${FEATURE:-pi}" --target aarch64-unknown-linux-gnu "$@"
[ "${FEATURE:-pi}" = pi ] || cp target/aarch64-unknown-linux-gnu/release/nowplaying-slint target/aarch64-unknown-linux-gnu/release/nowplaying-slint-sw
