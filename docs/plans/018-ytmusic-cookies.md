---
status: draft
spec: docs/specs/012-ytmusic-cookies.md
depends_on: [docs/plans/archive/003-provider-ytdlp.md, docs/plans/archive/017-tui-download-settings.md, docs/plans/archive/019-tui-daemon-settings.md]
---
# Plan 018: YouTube Music provider + browser cookies

## Scope
All of spec 012: the `ytmusic` provider (InnerTube search + yt-dlp fallback, music.youtube.com
downloads), the browser-cookie setting with auto-detection and retry, and the API and TUI
changes for both.

## Files / modules touched
- `crates/yamp-provider/src/lib.rs`: `RemoteTrack.album`.
- `crates/yamp-provider/src/cookies.rs` (new): `CookieSetting` parse/validate, browser
  detection (env/home closure for tests), shared live handle, cookie-error check.
- `crates/yamp-provider/src/ytdlp/{mod,download,search}.rs`: cookie args + auto retry;
  download URL as a parameter; shared yt-dlp core used by both providers.
- `crates/yamp-provider/src/ytmusic/` (new): `mod.rs` (`YtMusic` provider), `search.rs`
  (InnerTube request + parser), fixture `tests/fixtures/ytmusic_search.json` (trimmed).
- `crates/yamp-proto/src/dto.rs`: `Settings.{cookies_browser, cookies_browsers, cookies_detected}`, `RemoteTrack.album`.
- `crates/yampd/src/{config,settings,lib,dispatch}.rs`: `providers.ytdlp.cookies_browser`,
  validation + live apply + re-detect, `ytmusic` registered first.
- `crates/yamp-tui/src/views/{settings,download}.rs`, `app.rs`: `YouTube cookies` row,
  `Album` column.
- Docs: `docs/modules/{provider,proto,yampd,tui}.md`, README "Downloads", AGENTS index.

## Tasks
- [ ] 1. [S] `album: Option<String>` on `RemoteTrack` (crate + proto, `#[serde(default)]`), mapped in the dispatcher; `Settings` gains `cookies_browser` (default `"auto"`), `cookies_browsers`, `cookies_detected` (serde defaults). Proto round-trip tests.
- [ ] 2. [M] `cookies.rs`: `CookieSetting::{Auto, Off, Browser(spec)}` parse/validate (Y5), `detect(home)` → found browsers newest-first by cookie-DB mtime (Y6), `CookieHandle` (shared, live-updatable: setting + detected) → `Option<OsString>` args, `is_cookie_error(msg)`. Unit tests with temp home dirs.
- [ ] 3. [M] yt-dlp core takes a `CookieHandle`: search and download add `--cookies-from-browser`; in `auto` a cookie-looking failure retries once without cookies with a `warn` (Y7). Download URL becomes a parameter (youtube vs music). Existing tests pass + retry test (fake yt-dlp script).
- [ ] 4. [M] `ytmusic` provider: InnerTube search (Y1) with parser tests on a recorded trimmed fixture (title, artists, album, duration, skipped items), fallback to yt-dlp `#songs` flat search on parse failure (Y2), download via the shared core with the music URL (Y3). Ignored real-network test like `real_search`.
- [ ] 5. [M] yampd: config field + validation, `settings.get/set` for the three fields (set re-runs detection, updates the handle live, saves), register `ytmusic` then `ytdlp` with one shared handle (Y4), startup detection log. Config + dispatch tests.
- [ ] 6. [M] TUI: Settings `YouTube cookies` row (Y9: a daemon choice row on plan 019's fetch/set plumbing, cycle, toast on error); Download search `Album` column (Y10). Tests for cycling and the column layout.
- [ ] 7. [S] Real run: daemon + TUI, YTM search, download with `auto` cookies, switch to `ytdlp` with `o`, set cookies `off` from TUI. Update module docs, README, AGENTS index.

## Review notes
