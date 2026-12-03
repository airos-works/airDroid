# air/OS Mobile Kit

`MobileKit.h` is Mobile Kit version 3 from the air/OS Haiku fork (MIT
license), pinned so that airDroid builds the same with any SDK.

[Upstream header at 1b43406](https://github.com/airos-works/haiku/blob/1b434062978aed74ffa79a062faaf4d28b8966b5/headers/os/MobileKit.h)

Local change, from upstream commit 610010f56c (branch mobile-shell-prefs-a,
not yet on master): `TableView::Invoke()` sends a row's message only for
`B_CONTROL_INVOKED`, so that a tap no longer sends it twice (once when the
selection changes, once on release). Drop it when the pinned copy is updated.

Second local change, as upstream did in commit fd6760ec84 (branch
mobile-views): `Detail::ThreadSkin()` keeps the skin in a Haiku TLS slot
(`tls_allocate()`, `tls_address()`) instead of a `thread_local`. Haiku has
no static TLS block: in airDroid's binary, a PIE linked by rustc, the
`thread_local` needed an `R_X86_64_TPOFF64` relocation, which the runtime
loader rejects ("Troubles relocating: Bad data").
