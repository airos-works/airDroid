# airDroid

Android apps on air/OS. airDroid does what [Waydroid](https://github.com/waydroid/waydroid)
does on Linux (a full LineageOS Android, apps installed from `.apk` files
and split-APK bundles,
each app in its own desktop window or the whole Android UI in one), built for
air/OS:

* **Rust throughout**: the air/OS app, the VM's init and its compositor.
* **Be API, not Wayland**: Android's windows become BWindows; input comes
  from BViews.
* **No copies over a wire**: guest RAM is a shared file, so the app reads
  Android's frame buffers in place.
* **GPU acceleration**: Android's OpenGL ES runs on the host GPU through
  virgl (virglrenderer on air/OS's Mesa), and its frames are read from
  GPU memory straight into the windows. Vulkan on the host GPU (Venus)
  is a choice in the settings window, still experimental (NVIDIA with
  NVK, AMD with RADV and Intel with ANV).

What works, as in Waydroid: installing apps from `.apk` files (open one,
drop it on airDroid's window, or `airdroid app install`) and, beyond Waydroid, from the bundles stores
hand out for apps that come as several APKs (`.apkm`, `.xapk`, `.apks`),
each app in its own resizable window or the
whole Android UI in one, Deskbar entries for Android apps, keyboard, mouse
and touch, the clipboard both ways, sound and the microphone, Android's
notifications on the desktop, networking, a shared folder (`~/Android` is
`/sdcard/airOS`), and Waydroid's command line as `airdroid` (`shell`,
`logcat`, `app install|remove|launch|list|intent`, `prop`, `show-full-ui`,
`upgrade`, `status`, `stop`).

Haiku has no Linux kernel to share, so where Waydroid starts an LXC container,
airDroid starts a small Linux VM (QEMU with NVMM, the same stack as
air/OS's Docker `linuxvm`) whose only job is that container. It uses
Waydroid's own system and vendor images unchanged.

## Installing apps from a store

Open **Aurora Store** in airDroid's app list. Choose **Anonymous** or sign
in, select an app, and choose **Install**. The first time, Android asks
you to allow installs from Aurora Store. Confirm the installation and the
app appears in airDroid and in Deskbar under **Applications → Android apps**.

To use **Google Play Store**, enable it in airDroid's **Settings** and
restart Android with **Android → Stop** followed by **Android → Start**.
On the first start with Google Play enabled, airDroid downloads Waydroid's
Google apps image. Open **Google Play Store** from the app list and sign in.
Turning the setting off switches back on the next start. Apps you install
and their data stay on the same disk. The images include different built-in
apps, and Android can clear a built-in app's data when its package is
absent from the selected image.

If Google Play asks you to register the device, open the store once, then
run this in the air/OS Terminal to get its Google Services Framework ID.

```sh
airdroid shell -u 0 "sqlite3 /data/data/com.google.android.gsf/databases/gservices.db \"SELECT value FROM main WHERE name='android_id'\""
```

Enter that number on [Google's device registration page](https://www.google.com/android/uncertified/)
and restart Android after registration takes effect.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how it fits together,
[docs/BUILDING.md](docs/BUILDING.md) to build and test, and
[docs/STATUS.md](docs/STATUS.md) for where it stands.

<!-- airos-ci:latest-builds:start -->
## Latest builds

Built automatically by air/OS CI from commit `6bbc13a` on 2026-12-03 ([all files](https://github.com/airos-works/airDroid/releases/tag/latest)).

| Architecture | Package |
|---|---|
| x86_64 | [airdroid-0.1.0-204-x86_64.hpkg](https://github.com/airos-works/airDroid/releases/download/latest/airdroid-0.1.0-204-x86_64.hpkg) |

Install with `pkgman install <file>`, or copy the file into `/boot/system/packages`. Haiku SDK: x86_64 hrev60207-3265-ge9f04cee30, arm64 hrev60207-3249-g24e1b948cc.
<!-- airos-ci:latest-builds:end -->

## Layout

| Path | What |
|---|---|
| `crates/proto` | host ↔ guest wire protocol |
| `crates/guest` | `airdroid-guest`: the VM's PID 1 (container, compositor, app actions) |
| `crates/core` | host side: QEMU, qcow2 disks, guest memory, session, layer composition |
| `crates/devtool` | `airdroid-dev`: headless runner for Linux/KVM development |
| `apps/airdroid-haiku` | the air/OS app (Be API) |
| `kernel/` | guest kernel config fragment |
| `tools/` | build scripts (kernel, guest initramfs, Haiku cross build, packaging) |

License: GPL-3.0-or-later (Waydroid is GPL-3.0).
