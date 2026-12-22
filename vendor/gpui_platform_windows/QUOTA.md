# Changes for Quota

This is `gpui_platform_windows` 0.3.0 from crates.io (Apache-2.0, see `LICENSE-APACHE`)
with one change: windows are no longer repainted at every screen refresh while
there's nothing to draw. The original wakes the interface thread some 60 to 144
times a second for as long as any window is open, and the taskbar widget always is.

The vsync thread now sleeps until GPUI asks for a frame (`frame_waker` and
`schedule_frame`, which the macOS and web versions of GPUI already use), keeps going
for 250 ms after the last request, and otherwise runs once a second to notice a lost
GPU device or a change of virtual desktop. Touchpad gestures and draws that had to be
put off relied on the constant repaints, so they ask for frames too. Hidden and minimized
windows can't: Windows doesn't paint them, so GPUI would go on asking for as long as they
exist, and the widget's card is hidden most of the time.

Changed files: `vsync.rs` (`FrameDemand`), `platform.rs`, `window.rs`, `events.rs`,
`direct_manipulation.rs`. Search for `FRAME_DEMAND`. `Cargo.toml.orig` and `Cargo.lock`
were left out.

The version must match `gpui` in `app/Cargo.toml`. When updating GPUI, check whether
its Windows window has a `frame_waker`: if so, delete this folder and the
`[patch.crates-io]` entry in the main `Cargo.toml`. If not, apply the change again.
