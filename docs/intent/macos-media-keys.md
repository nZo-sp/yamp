# Intent: macOS media keys (Now Playing)

Status: **parked** (2026-12-17). Skipped from spec 048 D6 until someone can test on a Mac.
Start from the proposal below; the interview only needs to confirm it.

## Idea
A macOS backend of `yamp-media` (the existing `Backend` trait) with
`MPNowPlayingInfoCenter` (metadata, state, elapsed time) and `MPRemoteCommandCenter`
(play, pause, toggle, next, previous, stop), through `objc2-media-player`.

**Spike findings** (throwaway prototype, `cargo check --target aarch64-apple-darwin` only;
nothing ran on a Mac):
- *Unsafe*: every `objc2-media-player` 0.3 method is `unsafe fn` (unaudited bindings), and
  the `MPMediaItemProperty*` / `MPNowPlayingInfoProperty*` keys are extern statics. A
  minimal backend needs ~4 small `unsafe` blocks (command center setup, the info
  dictionary keys, `setNowPlayingInfo` / `setPlaybackState`). The MediaPlayer objects
  are not `Send`. Everything else is safe: `NSApplication::sharedApplication(mtm)`,
  `setActivationPolicy`, `run`, `stop` (objc2-app-kit, with a `MainThreadMarker`), and
  `DispatchQueue::main().exec_async` (dispatch2).
- *Main thread*: no Apple doc states it, but every working precedent runs an AppKit app
  and services its run loop: mpv started from a terminal sets the activation policy to
  accessory, moves its player to a pthread and ends `main` in `NSApp.run()`;
  spotify_player runs a winit loop on main; souvlaki says it "requires an
  AppDelegate/winit event loop" (its issue #23: no events without one). Nothing shows a
  bare `CFRunLoopRun()` is enough. So on macOS `yampd` must move tokio off the main
  thread.
- *Now Playing for a CLI*: mpv and spotify_player run as unbundled binaries; no source
  says a bundle or Info.plist is needed. macOS doesn't infer the state from audio:
  `playbackState` must be set (mpv sets `.paused` then `.playing` to claim the keys). The
  macOS 15.4 MediaRemote restrictions hit apps *reading* other apps' Now Playing, not
  publishers. Unknown until a Mac runs it: the name and icon Control Center shows, and
  whether a background daemon (no terminal) is picked.

**Proposal** (mpv pattern):
1. `yampd` on macOS: `run_daemon` creates `NSApplication` on the main thread (activation
   policy `Accessory`, no Dock icon), runs the tokio runtime on a `yampd-main` thread and
   ends in `app.run()`; when the runtime returns, it posts `stop` to the main queue and
   `run_daemon` returns its result. Other OSes unchanged.
2. `yamp-media` macOS backend `nowplaying.rs`: `publish` / `shutdown` coalesce into a
   shared latest-snapshot slot and post one drain to the main queue (`dispatch2`), so
   all MediaPlayer calls run on the main thread; command handlers (toggle, play, pause,
   next, previous, stop) map through `shared.rs` `Button`. Apply rules like SMTC:
   metadata on track change, `playbackState` always, elapsed time + rate on state change,
   seek or every 5 s. Shutdown removes the targets and clears the info.
3. `unsafe_code` stays denied workspace-wide; only `nowplaying.rs` gets
   `#![allow(unsafe_code)]`, each block with a `// SAFETY:` comment.
4. Unverified at runtime; the CHANGELOG says media keys on macOS are untested.

Alternative: no macOS backend now (`connect` keeps returning `Unavailable`), revisited
when someone can test on a Mac.
