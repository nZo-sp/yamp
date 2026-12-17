# Download providers

yamp has no download source of its own. Searching and downloading go through
**providers**: programs that you install and list in the config. A provider can be any
executable (a script, a Go or Rust binary...) that follows the contract below. This page
is for people who use providers and for people who write them.

## Security

yamp runs every provider you configure, with your user's rights, and never runs a
program you didn't name. You name a provider in the config file, or through a client
while the daemon listens only on a loopback address (see *Changing providers from the
TUI or the API*); a daemon reachable over the network refuses provider changes. A
provider is code you trust: install only providers whose source you know. You are also responsible for what you download with them (see the
README's *Disclaimer*).

## Configuring providers

Add one `[[providers]]` table per provider to `~/.config/yamp/config.toml`, then
restart the daemon:

```toml
[downloads]
subdir = "downloads"          # inside library_path

[[providers]]
name = "example"              # lowercase letters, digits, '_' and '-'; unique
command = "/path/to/provider" # absolute path, or a bare name looked up in PATH
args = []                     # optional, passed before the subcommand
auto_update = true            # optional (default true): run `update` at daemon start
```

With no providers configured, downloads are disabled and the TUI's Download view says
so. The old `[providers.<name>]` tables are rejected with a hint; the download folder
moved to `[downloads] subdir`.

In the TUI's Download view, the provider line shows the selected provider's name,
version and message, plus a running update's progress or the last update error. `u`
updates the selected provider. The HTTP API has `GET /providers`,
`GET /providers/{name}/search`, `POST /providers/{name}/update` and `POST /downloads`
(see `docs/reference.md`).

### Changing providers from the TUI or the API

The TUI's Settings view has a **Providers** group: one row per provider with its
version, state (available, unavailable with the message, updating with progress, or
the last update error) and the downloads running and queued for it. Keys: `u` updates
the provider, `Enter` edits a config entry's command, args and auto update, `a` adds an
entry (name first), `d` removes one after `[y/N]`. Args are space-separated; quote an
argument that holds spaces (`"a b"`). Providers built into a custom build can only be
updated.

Changes are saved to `config.toml` and apply when the daemon restarts; until then the
running providers stay as they are, the group says "restart the daemon to apply" and
the changed rows are marked. Over HTTP, `PUT /settings` with `providers` replaces the
whole list (validated like the config file; nothing is saved on an error). `GET
/settings` returns `providers` (saved), `providers_started`, `providers_editable` and
`providers_restart`.

Provider changes are allowed only when the daemon's `bind` is a loopback address
(`127.0.0.0/8` or `::1`). With any other `bind` they are refused with `403 forbidden`
and the group is read-only for every client; edit `config.toml` instead.

## The contract (protocol 1)

yamp starts a new process for every operation:

```text
<command> [args...] <subcommand> [options] [-- positional]
```

`command` and `args` come from the config. Every process gets:

- `YAMP_PROTOCOL=1`
- `YAMP_PROVIDER_DIR=<data_dir>/providers/<name>` (e.g.
  `~/.local/share/yamp/providers/example`): a private folder, created by yamp, for the
  provider's own tools, updates and caches.

### Output

The provider writes one JSON object per line on **stdout**, each with a `type` field:

| `type` | Fields |
|---|---|
| `result` | the subcommand's result (below), next to `type` |
| `progress` | `percent?` (0–100), `downloaded_bytes?`, `total_bytes?`, `speed_bps?`, `eta_secs?` |
| `error` | `message` |

Fields marked `?` are optional; unknown fields are ignored. Lines that aren't valid JSON
are ignored (logged at `debug`). **stderr** is free-form log text. Flush stdout after
each line.

An operation succeeds only when the process exits with code 0 **and** printed a `result`
line. Otherwise it fails with the `error` line's message; without one, with the last
non-empty stderr line (nonzero exit), or `exited with code N`.

### Subcommands

| Subcommand | Prints | Timeout |
|---|---|---|
| `info` | `result`: `{protocol: 1, version?, available, message?}` | 15 s |
| `search --limit N -- <query>` | `result`: `{tracks: [{id, title, artist?, duration_ms?, url?}]}` | 60 s |
| `download --work-dir <dir> -- <id>` | `progress`*, then `result`: `{path, meta?: {title, artist?, album?, year?}}` | none |
| `update` | `progress`*, then `result`: `{updated, version?}` | none |

- **`info`** runs at daemon start and after every `update`. If it fails, times out or
  reports a protocol other than 1, the provider is unavailable and the reason is shown.
  `available: false` with a `message` (e.g. "a needed tool is missing; press u") is the
  way to say "installed, but not usable yet".
- **`search`**: `id` is opaque to yamp and comes back as `download`'s positional
  argument. `artist` is shown as the uploader.
- **`download`**: `--work-dir` is an empty folder yamp created for this job, outside the
  library. Put the finished file there and print its `path` (absolute, or relative to the
  work dir). A path outside the work dir is a failure. yamp moves the file into the
  downloads folder (adding ` (2)`, ` (3)`... if the name is taken), writes `meta` into
  its tags, rescans the library and deletes the work dir. Name the file as it should
  appear in the library, e.g. `Artist - Title.m4a`; yamp plays mp3, flac, ogg, wav, m4a
  and aac. An empty `meta.title` falls back to the search result's title.
- **`update`** updates the provider itself or its tools (in `YAMP_PROVIDER_DIR`), with
  no questions asked. `updated: false` means it was already up to date. Write a no-op
  that prints `{"type":"result","updated":false}` if there is nothing to update.

### Cancelling

A provider should treat **stdin closing** as "abort now". To cancel an operation (a
cancelled or timed-out job, daemon shutdown), yamp closes the provider's stdin, waits
3 seconds, then kills it together with the processes it started: on Unix the provider
runs in a process group of its own and the whole group is killed; on Windows it runs in
a Job Object of its own and the whole job is terminated.

Don't leave processes running after you exit. On Windows the job is closed when the
operation ends, however it ends, and closing it stops anything still running in it.

### Concurrency

At most 2 downloads run at once, across all providers. Searches and updates can run
alongside them; yamp runs only one `update` per provider at a time. Several `search` or
`download` processes of the same provider may run at once, so don't hold exclusive locks
on files in `YAMP_PROVIDER_DIR` during them.

## Example provider

`yamp-provider-example` (`crates/yamp-provider/src/bin/yamp-provider-example.rs`) is the
reference implementation: a "local folder" provider. `search` matches file names under a
folder, `download` copies a file with progress, `update` does nothing. Build and try it by
hand:

```sh
cargo build -p yamp-provider --bin yamp-provider-example
P=target/debug/yamp-provider-example
$P --dir ~/Somewhere info
# {"type":"result","protocol":1,"version":"0.1.10","available":true}
$P --dir ~/Somewhere search --limit 5 -- bach
# {"type":"result","tracks":[{"id":"cello/Bach - Suite 1.flac","title":"Suite 1","artist":"Bach","url":"file:///…"}]}
mkdir /tmp/work && $P --dir ~/Somewhere download --work-dir /tmp/work -- 'cello/Bach - Suite 1.flac'
# {"type":"progress","percent":50.0,"downloaded_bytes":65536,"total_bytes":131072}
# {"type":"progress","percent":100.0,"downloaded_bytes":131072,"total_bytes":131072}
# {"type":"result","path":"/tmp/work/Bach - Suite 1.flac","meta":{"title":"Suite 1","artist":"Bach"}}
$P update
# {"type":"result","updated":false,"version":"0.1.10"}
```

Then use it from yamp:

```toml
[[providers]]
name = "example"
command = "/absolute/path/to/target/debug/yamp-provider-example"
args = ["--dir", "/home/me/Somewhere"]
```

Providers written in Rust can depend on the `yamp-provider` crate and use the serde types
in `yamp_provider::contract` (`Line`, `InfoResult`, `SearchResult`, `DownloadResult`,
`UpdateResult`, `Progress`) instead of writing the JSON by hand.

## Embedding a provider in a custom build

A Rust provider can also be compiled into yamp instead of running as a separate program.
A custom build is a Cargo project whose binary, named `yamp`, calls `yamp::run` with the
providers to embed:

```rust
use std::sync::Arc;
use yamp::{EmbeddedProvider, Extras, ProviderEnv};

fn main() -> anyhow::Result<()> {
    yamp::run(Extras {
        providers: vec![EmbeddedProvider::new("mine", |env: ProviderEnv| async move {
            // env.dir = <data_dir>/providers/mine, already created.
            Arc::new(my_provider::Mine::new(env.dir)) as Arc<dyn yamp_provider::Provider>
        })],
    })
}
```

- The provider implements `yamp_provider::Provider` (`name`, `available`, `status`,
  `update`, `search`, `download`); its `name()` must match the registered name.
- `download` gets the same kind of work folder as an external provider's `--work-dir`:
  fresh, empty, outside the library. Write everything there (temporary files too) and
  return the finished file's path inside it; yamp moves the file into the downloads
  folder and deletes the work folder.
- Embedded providers are registered before the `[[providers]]` entries; a config entry
  with the same name fails startup. They run `update` at every daemon start (in the
  background) and when the user asks.
- The daemon that `yamp` starts is `<current exe> --daemon`, so it gets the same extras.
- An embedded provider runs inside the daemon: a panic or a blocking call affects the
  whole player. Use async I/O and spawn blocking work.
- `contrib/linux-release.sh` can package a custom build: set `YAMP_MANIFEST`,
  `YAMP_PACKAGE` and `YAMP_ARCHIVE` (see the script's header).
