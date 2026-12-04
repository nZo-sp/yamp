# Spec 012: YouTube Music provider + browser cookies

Status: **draft** (2026-12-02; interview answers).

Touches `yamp-provider`, `yamp-proto`, `yampd`, `yamp-tui`.

## Problem
Downloads search plain YouTube (`ytsearch`), so hits are often music videos: intros,
skits, sound effects, other mixes. YouTube Music has the album version of a song under a
**different video id**. Changing the URL alone does nothing: the id picks the audio, so the
*search* must return YouTube Music song ids.
yt-dlp also runs without any account, so YouTube's bot checks and age gates hit more
often than they would with a signed-in browser session.

## Goals
1. A `ytmusic` provider: searches YouTube Music **songs** with title, artist, album and
   duration, and downloads the album version.
2. Every yt-dlp call can use the cookies of a local browser. The browser is detected
   automatically and can be set in the config and in the TUI.
3. Plain YouTube search stays available as a toggle in the Download pane.

## Decisions
| # | Decision | Why |
|---|---|---|
| Y1 | **Search API:** `ytmusic` searches by `POST https://music.youtube.com/youtubei/v1/search?prettyPrint=false` (InnerTube, client `WEB_REMIX`, songs filter `params`, signed out) with `reqwest`. Each `musicResponsiveListItemRenderer` gives the hit: id = `playlistItemData.videoId`; column 1 = title; column 2 runs split on ` • ` = artists, album, duration (`m:ss`/`h:mm:ss`). Items without a video id are skipped. Limit clamped to 1..=50 (one page, at most ~20 hits). 15 s timeout. | User choice: native search, so hits show artist/album/duration. yt-dlp's YTM search gives only id + title. |
| Y2 | **Search fallback:** if the response can't be parsed (not JSON, no item list), `ytmusic` falls back to `yt-dlp -J --flat-playlist "https://music.youtube.com/search?q=<q>#songs"` (title only) and logs a `warn`. HTTP/network errors don't fall back; they give `Failed`. | YouTube changes InnerTube's format without notice; yt-dlp follows it. A network error would fail the fallback too. |
| Y3 | **Download:** `ytmusic` downloads `https://music.youtube.com/watch?v=<id>` with the same yt-dlp code, format rules, metadata resolution, rename and cancellation as `ytdlp` (only the URL differs). Same id check (`[A-Za-z0-9_-]{1,64}`), same destination folder. `available()` is the same as for `ytdlp` (yt-dlp found). | One download path to maintain. YTM songs carry `track`/`artist`/`album`, so `resolve_meta` already gives clean tags. |
| Y4 | **Provider order:** `ytmusic` is registered first and `ytdlp` second, so it is the default in the TUI. `o` in the Download pane (already "next provider") switches between them. The pane shows the provider name as today. | User choice: toggle in the Download pane. Nothing new to learn. |
| Y5 | **Cookie setting:** config `providers.ytdlp.cookies_browser` (string, default `"auto"`), exposed as setting `cookies_browser`. Values: `auto`, `off`, or a yt-dlp browser spec `BROWSER[+KEYRING][:PROFILE]` where BROWSER is one of yt-dlp's (`brave chrome chromium edge firefox opera safari vivaldi whale`). Anything else → config error / `invalid_params`. It applies to **every** yt-dlp call of both providers (search and download) as `--cookies-from-browser <spec>`. The InnerTube search never sends cookies. | User choice: auto-detect, with a setting to override. yt-dlp does the cookie decryption (keyring), so yamp has no crypto code. |
| Y6 | **Detection (`auto`):** the daemon looks for the cookie databases of known browsers under `$HOME` (Chromium family: `~/.config/<dir>/*/Cookies` and `*/Network/Cookies`; Firefox: `~/.mozilla/firefox/*/cookies.sqlite` and `~/.config/mozilla/firefox/*/cookies.sqlite`). It picks the browser whose newest cookie database was **modified most recently** (the one in use). yt-dlp then picks that browser's most recently used profile itself. Nothing found → no cookies. Detection runs at startup and again on every `settings.set` of `cookies_browser`, and is logged at `info`. It doesn't check that the browser is signed in to YouTube. | Checking the login means decrypting cookies; the newest-database rule is good enough, and the setting covers the rest. |
| Y7 | **Cookie failures:** in `auto`, a yt-dlp call whose error looks like a cookie problem (last stderr line mentions cookies, the keyring or decryption) is retried **once without cookies** and logs a `warn`. With an explicit browser it fails with that error (no retry). | Auto mode must never make downloads worse than today. An explicit choice should report its problem. |
| Y8 | **API:** `Settings` gains `cookies_browser: String` (settable) and read-only `cookies_browsers: Vec<String>` (browsers found on this machine, newest first) and `cookies_detected: Option<String>` (what `auto` uses now), all `#[serde(default)]`. `RemoteTrack` (proto and crate) gains `album: Option<String>`, `#[serde(default)]`. No new methods. | Old clients ignore the new fields. The TUI needs the found list to offer choices. |
| Y9 | **TUI Settings:** a new row `YouTube cookies` in the Settings section. `←`/`→` cycles `auto` → `off` → each found browser → `auto`. A value set in the config file that isn't in the list is shown as is and kept until changed. `auto` is shown as `auto (chromium)` / `auto (none found)`. A change sends `settings.set {cookies_browser}`; an error → toast. Values come from `settings.get` (fetched when Settings opens and after a reconnect). | User choice: settable from the TUI. |
| Y10 | **TUI search hits:** the Download search pane gets an `Album` column, shown when there is room. | Album is how you tell the album version from a single or a compilation. |

## Behaviour notes
- The TUI and API are unchanged for `ytdlp` hits (`album` is `None`).
- Cookies are read on each yt-dlp call (yt-dlp has no cache), which takes well under a
  second.
- The jobs list shows `ytmusic` or `ytdlp` as each job's provider. A video id downloaded
  from both providers gives two jobs (the job key includes the provider). The second
  download is a duplicate file, handled by the existing dedup.

## Risks
- InnerTube is undocumented: the response format, the `clientVersion` or the songs
  `params` can change. The fallback (Y2) keeps search working, with titles only.
  Parser tests use a trimmed real response saved as a fixture.
- Reading Chromium cookies needs the desktop keyring (Secret Service / KWallet) to be
  unlocked. A daemon started before login, or without a session D-Bus, gets a cookie
  error; Y7 covers `auto`.
- yt-dlp's current "signature / n challenge solving failed" warnings (no JS runtime) are
  a separate provider-management problem; see `docs/modules/provider.md`.
- Signing in does not unlock Premium-only formats unless the account has Premium. That's
  a bonus, not a goal.

## Out of scope
- Signed-in InnerTube search, the user's YTM library, playlists, likes or history.
- A `cookies_file` (Netscape jar) setting.
- Searching albums or artists, downloading whole albums.
- Writing cookie handling in Rust (yt-dlp does it).
