#!/usr/bin/env bash
# The VM's userland: the guest daemon (static musl) as /init, with Alpine's
# busybox (debug shell) and e2fsprogs (formats the data disk) and the files
# under guest/overlay (layered over Android's system/vendor).
#   ARCH=x86_64 tools/build-guest.sh   -> build/ARCH/initramfs.img
set -euo pipefail
. "$(dirname "$0")/common.sh"
ALPINE_VERSION=3.22
ALPINE_ARCH=$([[ $ARCH == arm64 ]] && echo aarch64 || echo x86_64)
rustup target list --installed | grep -qx "$RUST_GUEST_TARGET" || rustup target add "$RUST_GUEST_TARGET"
(cd "$ROOT" && cargo build --release -p airdroid-guest --target "$RUST_GUEST_TARGET")
tree=$BUILD/guest-tree
rm -rf "$tree"
mkdir -p "$tree/usr/share/airdroid"
[[ -d $ROOT/guest/overlay ]] && cp -a "$ROOT/guest/overlay" "$tree/usr/share/airdroid/overlay"
# A regular Android system app, scanned by PackageManager on both image flavours.
# F-Droid's universal build of Aurora Store 4.8.4 (GPL-3.0-or-later).
aurora_apk=com.aurora.store_76.apk
aurora_sha256=fd9c75d90d0f4a7c132b9b4a5a2cf1992a45e03b8d8ff988b7dcfbc0db2c4d11
apk="$CACHE/$aurora_apk"
verify_aurora() { echo "$aurora_sha256  $1" | sha256sum --check --status; }
if [[ ! -f $apk ]] || ! verify_aurora "$apk"; then
	part=$(mktemp "$apk.XXXXXX")
	trap 'rm -f "$part"' EXIT
	# F-Droid moves older releases to its archive.
	curl -fsSL --retry 3 -o "$part" "https://f-droid.org/repo/$aurora_apk" ||
		curl -fsSL --retry 3 -o "$part" "https://f-droid.org/archive/$aurora_apk"
	verify_aurora "$part" || { echo "Aurora Store checksum mismatch" >&2; exit 1; }
	mv -f "$part" "$apk"
	trap - EXIT
fi
install -Dm644 "$apk" "$tree/usr/share/airdroid/overlay/system/system/app/AuroraStore/AuroraStore.apk"
python3 "$ROOT/tools/mkrootfs.py" --arch "$ALPINE_ARCH" --alpine "$ALPINE_VERSION" \
	--agent "${CARGO_TARGET_DIR:-$ROOT/target}/$RUST_GUEST_TARGET/release/airdroid-guest" --cache "$CACHE/alpine" \
	--tree "$tree" --out "$BUILD/initramfs.img" \
	alpine-baselayout busybox busybox-binsh musl e2fsprogs
