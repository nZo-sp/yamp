---
status: done
spec: docs/specs/006-live-spectrum.md
depends_on: [docs/plans/archive/008-tui-polish.md]
---
# Plan 010: Live spectrum

## Scope
Everything in spec 006: sink tap + FFT analysis in `yamp-audio`, `spectrum.subscribe` and the
per-connection `spectrum` event, the real small equalizer, the big visualizer with its rate
control, and the fallback for older daemons.

## Files / modules touched
- `Cargo.toml` (workspace dep `realfft`), `crates/yamp-audio/Cargo.toml`
- `crates/yamp-audio/src/spectrum.rs` (new: `Analyzer`, `Spectrum`, band math),
  `output/mod.rs` (`Sink` tap), `engine.rs` (`Engine::spectrum()`), `lib.rs`
- `crates/yamp-player/src/actor.rs` (`PlayerHandle::spectrum()`)
- `crates/yamp-proto/src/{method,event}.rs`
- `crates/yampd/src/{dispatch.rs, http/ws.rs, http/routes.rs, http/index.rs}` + tests
- `crates/yamp-tui/src/{app.rs, state.rs, mouse.rs}`, `views/{now_playing,anim,help}.rs`,
  new `views/spectrum.rs`
- Docs: `docs/modules/{audio,player,proto,api,tui}.md`, `README.md`, `AGENTS.md`

## Tasks
- [x] 1. [M] `yamp-audio::spectrum`: pure `Analyzer` (rolling 2048-sample mono window,
  Hann, `realfft`, 64 log bands 40 Hz–16 kHz, dB -70..0 → `u8`, bands above Nyquist 0,
  `clear()`); sample counter so callers can tell if new audio arrived. Tests: 1 kHz sine
  peaks in the right band, silence → all 0, band edges, Nyquist cut at low rates.
- [x] 2. [M] Sink tap: `Sink::fill` downmixes the pre-gain samples it reads to mono and
  pushes them into a tap ring (rtrb, 8192; drop on full); on a flush ack the sink pushes a
  NaN marker (`FLUSH_MARK`) where the analyzer clears its window (an epoch check raced:
  it discarded post-flush audio too). `Spectrum` handle (`Arc<Mutex<..>>` over the tap consumer +
  `Analyzer`; `bands(&mut seen) -> Option<[u8; 64]>` = `None` if no new samples since
  `seen`). `Engine::spectrum()`, `PlayerHandle::spectrum()`. Tests with `NullOutput`:
  playing a sine yields frames, pause yields `None`, seek clears.
- [x] 3. [S] Proto: `Method::SpectrumSubscribe {fps: u32}` (`spectrum.subscribe`) and
  `Event::Spectrum {bands: Vec<u8>}`; round-trip tests. Also `SPECTRUM_MAX_FPS`,
  `SPECTRUM_BANDS`, `Method::ws_only`; to keep the build green this task already added the
  dispatcher arm (`check_spectrum_fps`, REST → `invalid_request`), the index's "WebSocket
  only" entry + route-test exemption, and a no-op `Event::Spectrum` arm in the TUI `Store`.
- [x] 4. [M] Daemon: `ws.rs` intercepts the method before dispatch, keeps the
  connection's rate and tracks the playback state (snapshot + `status_changed`), runs an
  `interval` only while subscribed **and** Playing, sends `spectrum` when `bands()` returns
  `Some`. ws tests: subscribe → frames while playing, `fps: 0` → none, bad fps → `invalid_params`,
  other clients get none.
- [x] 5. [M] TUI data: `Store` spectrum state (64 smoothed bands, last frame time,
  `unsupported` per connection); fall per frame scaled by rate; bars → 0 after 300 ms
  without frames (frame tick). `App.spectrum_fps` (10/20/30, default 10) and the
  subscription sync (full-layout Now playing visible → rate, else 0; resend on connect and on
  change; `unknown_method` reply → `unsupported`). Tests for smoothing and the sync rule.
- [x] 6. [M] TUI small widget: the 2-row equalizer draws real bands (max per column group,
  `▁▂▃▄▅▆▇█`), flat when paused, hidden when stopped; fake animation when `unsupported`.
  Render tests.
- [x] 7. [M] TUI big visualizer: `v` toggles it in the full layout (replaces lyrics/queue),
  full-size bars green → yellow → red, border `◂ N fps ▸`; `r` cycles the rate; mouse
  clicks on `◂`/`▸` step it (`Hits`); "spectrum not supported by this daemon" when
  `unsupported`. `KEYMAP` + hints. Render and mouse tests.
- [x] 8. [S] Docs: module docs (audio, player, proto, api, tui), README, AGENTS index.

## Review notes
Reviewed against spec 006 (diff `8e3d5b4^..HEAD`). All decisions S1–S9 are implemented.
Deviation already noted in task 2: the flush is marked in the tap (`FLUSH_MARK`) instead of
an epoch check. Known limits:
- The compact layout keeps the fake equalizer: it doesn't subscribe (S7), so it has no data.
- The subscription follows the layout of the last draw (`App.main_area`); modals and the
  help overlay over Now playing keep it on.
- All watching connections share one analysis window; each gets a frame whenever new
  samples arrived since its own last frame.
- Device latency is not compensated (spec behaviour notes).
- Verified by unit/render/ws tests; not checked by eye on a real terminal with audio.

