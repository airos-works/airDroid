# Mobile view (air/OS Mobile)

airDroid declares Mobile Kit support (`resource(1, "Mobile Kit") #'MOBV'` in
`apps/airdroid-haiku/resources/airDroid.rdef`), so `MobileShell` lists it and
adopts its windows. Both the main window and every Android window call
`BMobileKit::PrepareWindow()`: under the shell they are primary windows that
fill the screen between its bars, and they switch back to their desktop
frames when the shell quits (`B_MOBILE_VIEW_CHANGED`), with Android running.

The Mobile Kit header is a pinned copy in
`apps/airdroid-haiku/native/mobile-kit/` (see `UPSTREAM.md`). It must not use
`thread_local`: airDroid is a PIE linked by rustc, and Haiku's runtime
loader has no static TLS (`R_X86_64_TPOFF64` fails with "Troubles
relocating: Bad data"). Check a build with
`readelf -rW airDroid | grep TPOFF` and `objdump -d airDroid | grep '%fs:'`
(both empty).

## Code

| File | What |
|------|------|
| `native/mobile.{h,cpp}` | `MobileManager`, the main window's touch presentation: state, buttons, the app grid and the settings pages |
| `native/protocol.h` | What both presentations share: the `AD_ACT_*` actions, the window messages that carry them, the `AD_PHASE_*` states and the settings with their choices (`AdMemoryChoices()` and so on, `AdSettingsText()`), also used by the desktop settings window |
| `native/host.cpp` | `MainWindow::SetMobileView()` swaps the menu bar and desktop layout for `MobileManager` and lifts the size limits; `AndroidWindow::SetMobileView()` lets the shell place Android's windows; `ad_settings_show()` fills the mobile settings pages instead of opening the settings window; `ad_main_set_phase()` |
| `src/engine.rs` | `set_phase()` reports where Android is (`host::main_set_phase()`) for the state and the Start/Stop button |

The mobile view talks to the engine through its window with the same
actions as the menus and buttons of the desktop window (`kMsgAction`,
`kMsgLaunchApp`, `kMsgRemoveApp`, `kMsgSaveSettings`); there is no second
copy of the engine's logic.

## Main window

The layout follows the window's width: below 18 x `TargetSize()` (810 pixels
at the default font) it is a phone, wider a tablet.

### Phone

- A title bar: the page title, Back on settings pages, and **+** (Install
  App: the engine opens the file panel, which adapts to the shell by itself)
  on the Apps tab.
- Android's state on an inset display: a lamp (green running, amber starting,
  stopping or downloading, grey stopped), the state in words, the engine's
  last message and a progress bar while something downloads or installs.
  Under it two pill buttons: **Start** / **Stop** (**Download Android** when
  it is not installed; disabled while it downloads or stops) and **Show
  Android** (which starts a stopped Android, as on the desktop).
- **Apps**: the installed Android apps as a grid of icons with their names.
  A tap opens the app; a long press (or a secondary click) opens a sheet
  with **Open** and **Uninstall**.
- **Settings** (the state strip makes way): grouped tables. Android
  (applies at its next start): Memory, Processors, Graphics, Screen density,
  each a page of choices with a check mark; Windows and input: Apps in their
  own windows, Mouse clicks are touches (switches); Shared folder: a switch
  and the folder (the directory file panel); Android's data: Download Android
  again and Start With New Data, each confirmed with a sheet. Changes are
  saved at once, as the settings window's Save does.
- A tab bar at the bottom: **Apps**, **Settings**.

### Tablet

The state and the buttons are a column on the left (the lamp over the
text); the pages are on the right, with Apps / Settings as a segmented
control in the title bar. No bottom bar.

## Android windows

- **Apps in their own windows** (multi-window): each Android task has a
  borderless window. Under the shell the window fills the work area, its
  edges and Android's caption no longer move or resize it, and Android's task
  is given the window's frame (`AD_TASK_BOUNDS`) whenever the shell moves or
  resizes it (rotation, the on-screen keyboard). When the engine asks to move
  the window to follow the task, the window keeps the shell's frame and tells
  Android again (at most once a second for the same frame). Back on the
  desktop, the restored frame goes to Android the same way.
- **Show Android** / single window: the window's size is Android's display
  size, as on the desktop (`AD_WINDOW_RESIZED`), so the display takes the
  phone or tablet shape and rotates with the screen.

## Testing

In a mobile test VM: copy the built `airDroid` to
`~/config/non-packaged/apps/` (it finds QEMU, the kernel and the firmware in
the installed package), quit an installed airDroid first, start it, then
`MobileShell`; check phone (720x1280) and tablet (1280x800), then quit the
shell and check the desktop window. Android itself needs NVMM: in a nested
VM it works with at most 4 vCPUs and starts slowly (see `docs/STATUS.md`).

## What was tested (2026-12-03)

In mobile test VM 11 (nested NVMM under QEMU/KVM), phone 720x1280 and
tablet 1280x800 under `MobileShell`, and back to the desktop (the frame
comes back as it was): the state strip in the starting, stopping and
stopped states, Stop, the Settings pages (a memory choice, the
switches and the folder panel all saved to `settings.json`), the
confirmation sheets, and the Install file panel.

Android itself did not come up there (the build host was loaded to ~140 on
48 cores and the nested guest stalled in RCU), so these are **untested**: the
app grid with real apps (tap to open, the long-press sheet's Open and
Uninstall), the Booted state, and Android windows under the shell (filling
the work area, rotation, the keyboard, task bounds following the shell, and
returning to the desktop). Test them on hardware with NVMM.

## Known gaps

- The shell restores the desktop frame it recorded; if the screen mode
  changed meanwhile the window can be partly off screen.
- The settings window's "Share a folder" path field becomes a folder chooser
  only (no typed paths) in the mobile pages.
- The app grid has no reordering or folders, and no search.
