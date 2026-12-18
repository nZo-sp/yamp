//! Settings section (spec 011 S6, spec 013): two groups of rows, **Daemon** (`config.toml`,
//! via `settings.get`/`settings.set`) and **TUI** (`tui.toml`). Choice rows: `←`/`→` pick
//! the previous / next value, `Enter` opens a picker list (`Output device`: the shared output
//! popup); TUI values are saved by the app at once, daemon values are sent as a `settings.set`
//! patch. The inline value list shows only the window around the current value that fits. Group headings can't be
//! selected; `Address` is read-only (D9). `Enter` on a path row edits it in place (D6);
//! a changed `Library folder` asks `[y/N]` first (D7).
//!
//! The **Providers** group (spec 044 E11) sits between them: one row per running provider
//! and per saved `[[providers]]` entry, built from `providers.list` and the daemon
//! settings, so the rows aren't a fixed table. `u` updates, `Enter` edits a config entry
//! (command → args → auto update), `a` adds one (name first), `d` removes one after
//! `[y/N]`. Entries are sent whole as `settings.set` `providers` and apply at the next
//! daemon start; off loopback the daemon refuses them and the group is read-only.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use yamp_proto::{AudioStatus, DownloadJob, DownloadState, Method, ProviderEntry, ProviderInfo};

use super::now_playing::{OUTPUT_KEYS, OutputKey, active_output_text, requested_choice};

use super::Action;
use super::input::{Prompt, PromptKey};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::settings::{FPS_CHOICES, PEAK_FALL_CHOICES, PEAK_HOLD_CHOICES, TuiSettings};
use crate::theme::{Palette, Theme, UiStyle};

/// What the daemon rows show (D4).
#[derive(Debug, Clone, Copy)]
pub enum Daemon<'a> {
    /// Not connected: `—`.
    Disconnected,
    /// Connected, `settings.get` not answered yet: `…`.
    Waiting,
    Loaded(&'a yamp_proto::Settings),
}

impl<'a> Daemon<'a> {
    fn settings(self) -> Option<&'a yamp_proto::Settings> {
        match self {
            Daemon::Loaded(s) => Some(s),
            _ => None,
        }
    }
}

/// One row of the pane, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    /// A group heading: name, settings file.
    Heading(&'static str, &'static str),
    LibraryPath,
    DownloadsSubdir,
    AutoLyrics,
    AgentInstruction,
    Address,
    SpectrumFps,
    PeakHold,
    PeakFall,
    OutputDevice,
    Output,
    EqReserve,
    Editor,
    /// Spec 049: how the TUI is drawn and its colours.
    Style,
    Palette,
    /// The Providers heading; its second cell says whether edits are possible or pending.
    ProvidersHeading,
    /// A provider row: an index into [`provider_rows`].
    Provider(usize),
    /// `+ add`: a new `[[providers]]` entry (only while editable).
    AddProvider,
    /// No provider and nothing to add (not selectable).
    NoProviders,
}

/// The rows before the Providers group.
const DAEMON_ITEMS: &[Item] = &[
    Item::Heading("Daemon", "config.toml"),
    Item::LibraryPath,
    Item::DownloadsSubdir,
    Item::AutoLyrics,
    Item::AgentInstruction,
    Item::Address,
    Item::OutputDevice,
    Item::Output,
    Item::EqReserve,
];

/// The rows after the Providers group.
const TUI_ITEMS: &[Item] = &[
    Item::Heading("TUI", "tui.toml"),
    Item::SpectrumFps,
    Item::PeakHold,
    Item::PeakFall,
    Item::Editor,
    Item::Style,
    Item::Palette,
];

/// Every row in display order, for `rows` provider rows.
fn items(rows: &[ProviderRow], daemon: Daemon) -> Vec<Item> {
    let mut v = DAEMON_ITEMS.to_vec();
    v.push(Item::ProvidersHeading);
    v.extend((0..rows.len()).map(Item::Provider));
    if editable(daemon) {
        v.push(Item::AddProvider);
    } else if rows.is_empty() {
        v.push(Item::NoProviders);
    }
    v.extend_from_slice(TUI_ITEMS);
    v
}

/// Whether provider entries can be changed: settings loaded and the daemon on loopback.
fn editable(daemon: Daemon) -> bool {
    daemon.settings().is_some_and(|d| d.providers_editable)
}

/// One row of the Providers group.
#[derive(Debug, Clone, PartialEq)]
struct ProviderRow {
    name: String,
    /// The running provider; `None` for a saved entry that runs after a restart.
    info: Option<ProviderInfo>,
    /// The saved `[[providers]]` entry; `None` for an embedded or removed provider.
    entry: Option<ProviderEntry>,
    /// Built into the daemon: can only be updated.
    embedded: bool,
    /// What a restart changes for this row.
    pending: Option<&'static str>,
}

/// The running providers (in `providers.list` order: embedded first, then external), then
/// the saved entries that aren't running yet. Without settings nothing is editable.
fn provider_rows(providers: &[ProviderInfo], daemon: Daemon) -> Vec<ProviderRow> {
    let d = daemon.settings();
    let saved = |name: &str| d.and_then(|d| d.providers.iter().find(|e| e.name == name));
    let started = |name: &str| d.and_then(|d| d.providers_started.iter().find(|e| e.name == name));
    let mut rows: Vec<ProviderRow> = providers
        .iter()
        .map(|p| {
            let entry = saved(&p.name).cloned();
            let start = started(&p.name);
            let embedded = d.is_some() && start.is_none();
            let pending = match (&entry, start) {
                _ if embedded || d.is_none() => None,
                (None, _) => Some("removed after restart"),
                (Some(e), Some(s)) if e != s => Some("changed after restart"),
                _ => None,
            };
            ProviderRow {
                name: p.name.clone(),
                info: Some(p.clone()),
                entry,
                embedded,
                pending,
            }
        })
        .collect();
    for e in d.map_or(&[][..], |d| &d.providers) {
        if !providers.iter().any(|p| p.name == e.name) {
            rows.push(ProviderRow {
                name: e.name.clone(),
                info: None,
                entry: Some(e.clone()),
                embedded: false,
                pending: Some("after restart"),
            });
        }
    }
    rows
}

/// A provider row's value: version, state, jobs and what a restart changes.
fn provider_value(
    row: &ProviderRow,
    jobs: &BTreeMap<u64, DownloadJob>,
    p: &Palette,
) -> Line<'static> {
    let mut spans = Vec::new();
    let Some(info) = &row.info else {
        spans.push(Span::styled("not running", p.dim));
        if let Some(pending) = row.pending {
            spans.push(Span::styled(format!(" · {pending}"), p.warning));
        }
        return Line::from(spans);
    };
    if let Some(v) = &info.version {
        spans.push(Span::styled(format!("{v} "), p.dim));
    }
    let state = match &info.update {
        Some(u) if u.running => Span::styled(
            match u.progress.percent {
                Some(pct) => format!("updating {pct:.0}%"),
                None => "updating…".into(),
            },
            p.warning,
        ),
        Some(u) => Span::styled(
            format!(
                "update failed: {}",
                u.error.as_deref().unwrap_or("unknown error")
            ),
            p.error,
        ),
        None if !info.available => Span::styled(
            match &info.message {
                Some(m) => format!("unavailable: {m}"),
                None => "unavailable".into(),
            },
            p.error,
        ),
        None => Span::styled("available", p.success),
    };
    spans.push(state);
    let count = |state| {
        jobs.values()
            .filter(|j| j.provider == row.name && j.state == state)
            .count()
    };
    let (running, queued) = (count(DownloadState::Running), count(DownloadState::Queued));
    if running + queued > 0 {
        spans.push(Span::raw(format!(" · {running} running, {queued} queued")));
    }
    if row.embedded {
        spans.push(Span::styled(" · built in", p.dim));
    }
    if let Some(pending) = row.pending {
        spans.push(Span::styled(format!(" · {pending}"), p.warning));
    }
    Line::from(spans)
}

/// Splits an args line on whitespace; `"…"` keeps spaces inside one argument.
fn split_args(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur: Option<String> = None;
    let mut quoted = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.get_or_insert_with(String::new);
            }
            c if c.is_whitespace() && !quoted => args.extend(cur.take()),
            c => cur.get_or_insert_with(String::new).push(c),
        }
    }
    args.extend(cur);
    args
}

/// The args as one line for [`split_args`]: an argument that is empty or holds whitespace
/// is quoted.
fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty() || a.chars().any(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `settings.set` with only `providers`.
fn set_providers(list: Vec<ProviderEntry>) -> Action {
    Action::DaemonSetting(Method::SettingsSet {
        library_path: None,
        downloads_subdir: None,
        volume: None,
        lyrics_auto_fetch: None,
        output_device: None,
        agent_instruction: None,
        reserve_db: None,
        providers: Some(list),
    })
}

/// A step of the provider entry form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Only when adding.
    Name,
    Command,
    Args,
    AutoUpdate,
}

/// An open add or edit of a `[[providers]]` entry.
#[derive(Debug)]
struct ProviderForm {
    /// Adding a new entry (else editing the one named `entry.name`).
    new: bool,
    entry: ProviderEntry,
    step: Step,
    /// The text of the `Name`/`Command`/`Args` step.
    prompt: Prompt,
}

impl ProviderForm {
    fn add() -> Self {
        Self {
            new: true,
            entry: ProviderEntry {
                name: String::new(),
                command: String::new(),
                args: Vec::new(),
                auto_update: true,
            },
            step: Step::Name,
            prompt: Prompt::new("name", ""),
        }
    }

    fn edit(entry: ProviderEntry) -> Self {
        let prompt = Prompt::new("command", entry.command.clone());
        Self {
            new: false,
            entry,
            step: Step::Command,
            prompt,
        }
    }

    /// `⏎` on the current step: the next step, or `true` when the entry is complete. An
    /// empty name or command stays on its step.
    fn advance(&mut self) -> bool {
        let text = self.prompt.text.trim().to_string();
        match self.step {
            Step::Name if text.is_empty() => {}
            Step::Name => {
                self.entry.name = text;
                self.step = Step::Command;
                self.prompt = Prompt::new("command", self.entry.command.clone());
            }
            Step::Command if text.is_empty() => {}
            Step::Command => {
                self.entry.command = text;
                self.step = Step::Args;
                self.prompt = Prompt::new("args", join_args(&self.entry.args));
            }
            Step::Args => {
                self.entry.args = split_args(&text);
                self.step = Step::AutoUpdate;
            }
            Step::AutoUpdate => return true,
        }
        false
    }

    /// The step's number and count (the name step only when adding).
    fn progress(&self) -> (usize, usize) {
        let n = if self.new { 4 } else { 3 };
        let i = match self.step {
            Step::Name => 1,
            Step::Command => 2,
            Step::Args => 3,
            Step::AutoUpdate => 4,
        };
        (i - (4 - n), n)
    }
}

const ON_OFF: [&str; 2] = ["off", "on"];

/// Millisecond choices as `N ms`, and the index of `current` (0 when not listed).
fn ms_choices(choices: &[u32], current: u32) -> (Vec<String>, usize) {
    (
        choices.iter().map(|v| format!("{v} ms")).collect(),
        choices.iter().position(|v| *v == current).unwrap_or(0),
    )
}

/// Named choices and the index of `current` (0 when unknown).
fn name_choices(names: &[&str], current: &str) -> (Vec<String>, usize) {
    (
        names.iter().map(|n| n.to_string()).collect(),
        names.iter().position(|n| *n == current).unwrap_or(0),
    )
}

/// `EQ reserve` choices in dB (the daemon allows `0..=12`).
const RESERVE_CHOICES: std::ops::RangeInclusive<u8> = 0..=12;

impl Item {
    fn selectable(self) -> bool {
        !matches!(
            self,
            Item::Heading(..) | Item::ProvidersHeading | Item::NoProviders
        )
    }

    fn label(self) -> &'static str {
        match self {
            Item::Heading(h, _) => h,
            Item::LibraryPath => "Library folder",
            Item::DownloadsSubdir => "Downloads folder",
            Item::AutoLyrics => "Auto lyrics",
            Item::AgentInstruction => "Agent instruction",
            Item::Address => "Address",
            Item::SpectrumFps => "Spectrum fps",
            Item::PeakHold => "Peak hold",
            Item::PeakFall => "Peak fall",
            Item::Editor => "Editor",
            Item::Style => "Style",
            Item::Palette => "Palette",
            Item::OutputDevice => "Output device",
            Item::Output => "Output",
            Item::EqReserve => "EQ reserve",
            Item::ProvidersHeading => "Providers",
            Item::Provider(_) => "Provider",
            Item::AddProvider => "+ add",
            Item::NoProviders => "none",
        }
    }

    /// The help modal's text (spec 035 D3, D6); empty for headings.
    fn doc(self) -> &'static str {
        match self {
            Item::Heading(..) | Item::ProvidersHeading | Item::NoProviders => "",
            Item::Provider(_) => {
                "A download provider: a program yamp runs to search and download (see \
                 docs/providers.md). The row shows its version, its state and the downloads \
                 running and queued for it. Config entries can be changed only while the \
                 daemon listens on a loopback address; changes are saved to config.toml and \
                 apply when the daemon restarts. Providers built into this build can only be \
                 updated."
            }
            Item::AddProvider => {
                "Adds a download provider entry to config.toml: its name, the command that \
                 runs it, its arguments and whether it updates itself at daemon start. It \
                 runs after the daemon restarts."
            }
            Item::LibraryPath => {
                "The folder yamp scans for music. A change asks for confirmation, then \
                 rescans the library in the background."
            }
            Item::DownloadsSubdir => {
                "Where downloaded songs are saved, inside the library folder. New downloads \
                 use the new folder."
            }
            Item::AutoLyrics => {
                "When on, the daemon looks up lyrics for a song without lyrics when it starts \
                 playing. You can still fetch them by hand from the song modal."
            }
            Item::AgentInstruction => {
                "Text served at /llms.txt for AI agents that drive yamp through the HTTP API. \
                 ⏎ opens it in the Editor setting's editor. Save it blank to go back to the \
                 built-in instructions."
            }
            Item::Address => {
                "The address and port the daemon listens on. Read-only here: edit bind and \
                 port in config.toml and restart the daemon."
            }
            Item::OutputDevice => {
                "The audio device yamp prefers. 'default' follows the system's default device. \
                 A change applies at once. If the chosen device is busy or missing, yamp plays \
                 on the system default and returns to it when it can be opened."
            }
            Item::Output => {
                "The device playing right now (read-only). It differs from Output device \
                 when the preferred one is busy or missing."
            }
            Item::EqReserve => {
                "Level room kept so EQ boosts can keep the loudness of a flat curve: \
                 everything plays this much quieter, and boosting curves use the room instead \
                 of being turned down. 0 turns it off (boosts are then only turned down to \
                 avoid clipping). A change applies at once."
            }
            Item::SpectrumFps => {
                "How often the live spectrum in Now playing redraws. Higher is smoother and \
                 uses more CPU."
            }
            Item::PeakHold => {
                "How long the dot marking each spectrum bar's recent peak stays put before \
                 it falls back. 0 lets it fall at once."
            }
            Item::PeakFall => {
                "How long a spectrum peak dot takes to fall from the top to the bottom once \
                 its hold is over. Lower is faster."
            }
            Item::Editor => "The command used to edit lyrics and the agent instruction.",
            Item::Style => {
                "How the TUI is drawn: classic uses line borders on the terminal's \
                 background; filled draws solid panels without line borders. A change \
                 applies at once."
            }
            Item::Palette => {
                "The colours, in either style. terminal uses the terminal's own colours; \
                 graphite, amber and light use the 256-colour palette. A change applies at \
                 once."
            }
        }
    }

    /// The modal's `Values:` line: allowed values or format, with the default.
    fn values(self) -> &'static str {
        match self {
            Item::Heading(..) | Item::Output | Item::ProvidersHeading | Item::NoProviders => "—",
            Item::Provider(_) | Item::AddProvider => {
                "name: lowercase letters, digits, _ and -, unique; command: an absolute path or \
                 a name in PATH; args: space-separated, \"quoted\" to keep spaces; auto update: \
                 on / off, default on"
            }
            Item::LibraryPath if cfg!(windows) => {
                "absolute path to an existing folder, ~ expanded; default %USERPROFILE%\\Music"
            }
            Item::LibraryPath => "absolute path to an existing folder, ~ expanded; default ~/Music",
            Item::DownloadsSubdir => "relative path, no ..; default downloads",
            Item::AutoLyrics => "on / off; default on",
            Item::AgentInstruction => "free text; default built-in",
            Item::Address => "bind:port; default 127.0.0.1:7373",
            Item::OutputDevice => "default or a listed device; default default",
            Item::SpectrumFps => "10 / 20 / 30; default 10",
            Item::PeakHold => "0..1000 ms; default 400 ms",
            Item::PeakFall => "250..2000 ms; default 750 ms",
            Item::EqReserve => "0..12 dB in 1 dB steps; default 6",
            Item::Editor if cfg!(windows) => "a command; blank uses VISUAL, EDITOR, then notepad",
            Item::Editor => "a command; blank uses VISUAL, EDITOR, then vi",
            Item::Style => "classic / filled; default classic",
            Item::Palette => "terminal / graphite / amber / light; default terminal",
        }
    }

    /// The modal's `Keys:` line: what acts on this row, from its kind.
    fn keys(self) -> &'static str {
        match self {
            Item::AutoLyrics
            | Item::OutputDevice
            | Item::EqReserve
            | Item::SpectrumFps
            | Item::PeakHold
            | Item::PeakFall
            | Item::Style
            | Item::Palette => {
                "←/→ previous / next value · ⏎ pick from a list (↑↓, ⏎ confirm, Esc cancel)"
            }
            Item::LibraryPath | Item::DownloadsSubdir | Item::Editor => {
                "⏎ edit in place, then ⏎ save · Esc cancel"
            }
            Item::AgentInstruction => "⏎ open in the Editor setting's editor",
            Item::Provider(_) => {
                "u update · ⏎ edit command, args, auto update · a add · d remove ([y/N])"
            }
            Item::AddProvider => "⏎ or a: name, command, args, auto update (⏎ next, Esc cancel)",
            Item::Heading(..)
            | Item::Address
            | Item::Output
            | Item::ProvidersHeading
            | Item::NoProviders => "none: read-only",
        }
    }

    /// The modal's `Stored in:` line: file and key.
    fn stored(self) -> &'static str {
        match self {
            Item::Heading(..) | Item::Output | Item::ProvidersHeading | Item::NoProviders => "—",
            Item::Provider(_) | Item::AddProvider => {
                "config.toml [[providers]] name, command, args, auto_update"
            }
            Item::LibraryPath => "config.toml library_path",
            Item::DownloadsSubdir => "config.toml downloads.subdir",
            Item::AutoLyrics => "config.toml [lyrics] auto_fetch",
            Item::AgentInstruction => "config.toml agent_instruction",
            Item::Address => "config.toml bind, port",
            Item::OutputDevice => "config.toml output_device",
            Item::EqReserve => "config.toml [audio] reserve_db",
            Item::SpectrumFps => "tui.toml spectrum_fps",
            Item::PeakHold => "tui.toml peak_hold_ms",
            Item::PeakFall => "tui.toml peak_fall_ms",
            Item::Editor => "tui.toml editor",
            Item::Style => "tui.toml style",
            Item::Palette => "tui.toml palette",
        }
    }

    /// A choice row's choices and the index of the current one; `None` for other rows,
    /// and for daemon rows without values.
    fn choices(
        self,
        tui: &TuiSettings,
        daemon: Daemon,
        audio: &AudioStatus,
    ) -> Option<(Vec<String>, usize)> {
        match self {
            Item::SpectrumFps => Some((
                FPS_CHOICES.iter().map(u32::to_string).collect(),
                FPS_CHOICES
                    .iter()
                    .position(|f| *f == tui.spectrum_fps)
                    .unwrap_or(0),
            )),
            Item::PeakHold => Some(ms_choices(&PEAK_HOLD_CHOICES, tui.peak_hold_ms)),
            Item::PeakFall => Some(ms_choices(&PEAK_FALL_CHOICES, tui.peak_fall_ms)),
            Item::Style => Some(name_choices(&UiStyle::NAMES, &tui.style)),
            Item::Palette => Some(name_choices(&Palette::NAMES, &tui.palette)),
            Item::AutoLyrics => daemon.settings().map(|d| {
                (
                    ON_OFF.iter().map(|s| s.to_string()).collect(),
                    usize::from(d.lyrics_auto_fetch),
                )
            }),
            Item::OutputDevice => daemon.settings().map(|_| {
                let mut choices = vec!["default".to_string()];
                choices.extend(audio.devices.iter().map(|d| d.name.clone()));
                (choices, requested_choice(audio))
            }),
            Item::EqReserve => daemon.settings().map(|d| {
                let current = d.reserve_db.round().clamp(
                    *RESERVE_CHOICES.start() as f32,
                    *RESERVE_CHOICES.end() as f32,
                );
                (
                    RESERVE_CHOICES.map(|db| format!("{db} dB")).collect(),
                    current as usize - usize::from(*RESERVE_CHOICES.start()),
                )
            }),
            _ => None,
        }
    }

    /// The text of a non-choice row.
    fn text(self, tui: &TuiSettings, daemon: Daemon, audio: &AudioStatus) -> String {
        if self == Item::Editor {
            return if tui.editor.is_empty() {
                "environment (VISUAL/EDITOR/vi)".into()
            } else {
                tui.editor.clone()
            };
        }
        if self == Item::Output {
            return active_output_text(&audio.active);
        }
        let Some(d) = daemon.settings() else {
            return match daemon {
                Daemon::Disconnected => "—",
                _ => "…",
            }
            .into();
        };
        match self {
            Item::LibraryPath => d.library_path.clone(),
            Item::DownloadsSubdir => d.downloads_subdir.clone(),
            Item::Address => format!("{}:{}", d.bind, d.port),
            Item::AgentInstruction => {
                if d.agent_instruction.is_empty() {
                    "built-in".into()
                } else {
                    d.agent_instruction.clone()
                }
            }
            _ => String::new(),
        }
    }

    /// Moves a choice row's value `step` choices along, clamped at the ends.
    fn step(
        self,
        tui: &mut TuiSettings,
        daemon: Daemon,
        audio: &AudioStatus,
        step: isize,
    ) -> Action {
        let Some((choices, i)) = self.choices(tui, daemon, audio) else {
            return Action::Redraw;
        };
        let j = (i as isize + step).clamp(0, choices.len() as isize - 1) as usize;
        self.choose(tui, daemon, audio, j)
    }

    /// Sets a choice row to choice `j`; nothing when it is already the current one (or out
    /// of range, or the row has no values). `Output device` `default` is always sent while a
    /// device is stored: an unlisted stored device also shows as `default`.
    fn choose(
        self,
        tui: &mut TuiSettings,
        daemon: Daemon,
        audio: &AudioStatus,
        j: usize,
    ) -> Action {
        let Some((choices, i)) = self.choices(tui, daemon, audio) else {
            return Action::Redraw;
        };
        let clears_stale = self == Item::OutputDevice && j == 0 && audio.requested.is_some();
        if (j == i && !clears_stale) || j >= choices.len() {
            return Action::Redraw;
        }
        match self {
            Item::SpectrumFps => {
                tui.spectrum_fps = FPS_CHOICES[j];
                Action::SettingsChanged
            }
            Item::PeakHold => {
                tui.peak_hold_ms = PEAK_HOLD_CHOICES[j];
                Action::SettingsChanged
            }
            Item::PeakFall => {
                tui.peak_fall_ms = PEAK_FALL_CHOICES[j];
                Action::SettingsChanged
            }
            Item::Style => {
                tui.style = UiStyle::NAMES[j].to_string();
                Action::SettingsChanged
            }
            Item::Palette => {
                tui.palette = Palette::NAMES[j].to_string();
                Action::SettingsChanged
            }
            Item::AutoLyrics => Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: Some(j == 1),
                output_device: None,
                agent_instruction: None,
                reserve_db: None,
                providers: None,
            }),
            Item::OutputDevice => Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: Some(if j == 0 {
                    None
                } else {
                    Some(audio.devices[j - 1].id.clone())
                }),
                agent_instruction: None,
                reserve_db: None,
                providers: None,
            }),
            Item::EqReserve => Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: None,
                agent_instruction: None,
                reserve_db: Some(f32::from(*RESERVE_CHOICES.start()) + j as f32),
                providers: None,
            }),
            _ => Action::Redraw,
        }
    }

    fn is_daemon(self) -> bool {
        matches!(
            self,
            Item::LibraryPath
                | Item::DownloadsSubdir
                | Item::AutoLyrics
                | Item::Address
                | Item::OutputDevice
                | Item::EqReserve
                | Item::AgentInstruction
        )
    }
}

/// An open edit of a path row (on the cursor's row).
#[derive(Debug)]
enum Edit {
    Typing(Prompt),
    /// D7: the new `Library folder`, waiting for `y`.
    Confirm(String),
    /// The picker popup of a choice row (not `Output device`, which opens the shared
    /// output popup): the highlighted choice.
    Pick(usize),
    /// Adding or editing a `[[providers]]` entry.
    Provider(ProviderForm),
    /// Removing the named `[[providers]]` entry, waiting for `y`.
    Remove(String),
}

#[derive(Debug)]
pub struct Settings {
    /// Index into the rows ([`items`]); never a heading.
    cursor: usize,
    edit: Option<Edit>,
    /// The `?` modal with the cursor row's doc is open (spec 035).
    doc_open: bool,
    audio: AudioStatus,
    /// The daemon's `providers.list`, kept by the app.
    providers: Vec<ProviderInfo>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cursor: first_selectable(),
            edit: None,
            doc_open: false,
            audio: AudioStatus::default(),
            providers: Vec::new(),
        }
    }
}

const COLUMNS: [Constraint; 2] = [Constraint::Length(18), Constraint::Fill(1)];

fn first_selectable() -> usize {
    DAEMON_ITEMS
        .iter()
        .position(|i| i.selectable())
        .unwrap_or(0)
}

impl Settings {
    /// `↑`/`↓`/`g`/`G` select, `←`/`→` (or `Enter` and the picker) change a choice row: a TUI one changes
    /// `tui` (→ [`Action::SettingsChanged`]), a daemon one asks for a `settings.set`
    /// (→ [`Action::DaemonSetting`]; nothing while `daemon` has no values).
    pub fn set_audio(&mut self, audio: &AudioStatus) {
        self.audio = audio.clone();
    }

    /// The daemon's providers (`providers.list` and `provider_changed`).
    pub fn set_providers(&mut self, providers: &[ProviderInfo]) {
        self.providers = providers.to_vec();
    }

    /// The provider rows and every row, for `daemon`.
    fn rows(&self, daemon: Daemon) -> (Vec<ProviderRow>, Vec<Item>) {
        let rows = provider_rows(&self.providers, daemon);
        let items = items(&rows, daemon);
        (rows, items)
    }

    /// The cursor row, moved to a selectable one if the rows changed under it.
    fn fix_cursor(&mut self, items: &[Item]) {
        if items.get(self.cursor).is_some_and(|i| i.selectable()) {
            return;
        }
        self.cursor = self.cursor.min(items.len().saturating_sub(1));
        if !self.move_in(items, -1) {
            self.move_in(items, 1);
        }
    }

    pub fn on_key(&mut self, key: KeyEvent, tui: &mut TuiSettings, daemon: Daemon) -> Action {
        let (rows, items) = self.rows(daemon);
        if self.edit.is_some() {
            return self.edit_key(key, tui, daemon, &items);
        }
        self.fix_cursor(&items);
        let Some(k) = lookup(&[SETTINGS_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        let item = items[self.cursor];
        let row = match item {
            Item::Provider(i) => rows.get(i),
            _ => None,
        };
        let in_group = matches!(item, Item::Provider(_) | Item::AddProvider);
        match k {
            SettingsKey::Up => _ = self.move_in(&items, -1),
            SettingsKey::Down => _ = self.move_in(&items, 1),
            SettingsKey::Top => self.cursor = first_selectable(),
            SettingsKey::Bottom => {
                self.cursor = items.iter().rposition(|i| i.selectable()).unwrap_or(0)
            }
            SettingsKey::Doc => self.doc_open = true,
            SettingsKey::Prev => return item.step(tui, daemon, &self.audio, -1),
            SettingsKey::Next => return item.step(tui, daemon, &self.audio, 1),
            SettingsKey::Update => {
                if let Some(info) = row.and_then(|r| r.info.as_ref())
                    && !info.update.as_ref().is_some_and(|u| u.running)
                {
                    return Action::Command(Method::ProviderUpdate {
                        name: info.name.clone(),
                    });
                }
                return Action::Ignored;
            }
            SettingsKey::Add if in_group && editable(daemon) => {
                if let Some(add) = items.iter().position(|i| *i == Item::AddProvider) {
                    self.cursor = add;
                }
                self.edit = Some(Edit::Provider(ProviderForm::add()));
            }
            SettingsKey::Remove if editable(daemon) => {
                let Some(e) = row.and_then(|r| r.entry.as_ref()) else {
                    return Action::Ignored;
                };
                self.edit = Some(Edit::Remove(e.name.clone()));
            }
            // Elsewhere these keys fall through, as before the Providers group.
            SettingsKey::Add | SettingsKey::Remove => return Action::Ignored,
            SettingsKey::Enter => match (item, daemon.settings()) {
                (Item::Provider(_), _) if editable(daemon) => {
                    if let Some(e) = row.and_then(|r| r.entry.clone()) {
                        self.edit = Some(Edit::Provider(ProviderForm::edit(e)));
                    }
                }
                (Item::AddProvider, _) if editable(daemon) => {
                    self.edit = Some(Edit::Provider(ProviderForm::add()));
                }
                (Item::LibraryPath | Item::DownloadsSubdir, Some(_)) => {
                    let text = item.text(tui, daemon, &self.audio);
                    self.edit = Some(Edit::Typing(Prompt::new(item.label(), text)));
                }
                (Item::AgentInstruction, Some(_)) => return Action::EditAgentInstruction,
                (Item::Editor, _) => {
                    self.edit = Some(Edit::Typing(Prompt::new(item.label(), tui.editor.clone())));
                }
                (Item::OutputDevice, Some(_)) => return Action::OpenOutput,
                _ => {
                    if let Some((_, current)) = item.choices(tui, daemon, &self.audio) {
                        self.edit = Some(Edit::Pick(current));
                    }
                }
            },
        }
        Action::Redraw
    }

    fn edit_key(
        &mut self,
        key: KeyEvent,
        tui: &mut TuiSettings,
        daemon: Daemon,
        items: &[Item],
    ) -> Action {
        let item = items.get(self.cursor).copied().unwrap_or(Item::NoProviders);
        let saved = || {
            daemon
                .settings()
                .map_or_else(Vec::new, |d| d.providers.clone())
        };

        let patch = |path: String| {
            let (library_path, downloads_subdir) = match item {
                Item::LibraryPath => (Some(path), None),
                _ => (None, Some(path)),
            };
            Action::DaemonSetting(Method::SettingsSet {
                library_path,
                downloads_subdir,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: None,
                agent_instruction: None,
                reserve_db: None,
                providers: None,
            })
        };
        match self.edit.as_mut() {
            Some(Edit::Typing(prompt)) => match prompt.on_key(key) {
                PromptKey::Editing => Action::Redraw,
                PromptKey::Cancel => {
                    self.edit = None;
                    Action::Redraw
                }
                PromptKey::Submit => {
                    let text = prompt.text.trim().to_string();
                    self.edit = None;
                    if (item == Item::Editor && text == tui.editor)
                        || (item != Item::Editor && text == item.text(tui, daemon, &self.audio))
                    {
                        Action::Redraw
                    } else if item == Item::Editor {
                        tui.editor = text;
                        Action::SettingsChanged
                    } else if item == Item::LibraryPath {
                        self.edit = Some(Edit::Confirm(text));
                        Action::Redraw
                    } else {
                        patch(text)
                    }
                }
            },
            Some(Edit::Pick(cursor)) => {
                let n = item
                    .choices(tui, daemon, &self.audio)
                    .map_or(0, |(c, _)| c.len());
                match lookup(&[OUTPUT_KEYS], key, Phase::Bubble) {
                    Some(OutputKey::Up) => *cursor = cursor.saturating_sub(1),
                    Some(OutputKey::Down) => *cursor = (*cursor + 1).min(n.saturating_sub(1)),
                    Some(OutputKey::Apply) => {
                        let j = *cursor;
                        self.edit = None;
                        return item.choose(tui, daemon, &self.audio, j);
                    }
                    Some(OutputKey::Cancel) => self.edit = None,
                    None => {}
                }
                Action::Redraw
            }
            Some(Edit::Confirm(_)) => {
                let Some(Edit::Confirm(path)) = self.edit.take() else {
                    unreachable!("matched above");
                };
                match lookup(&[PATH_CONFIRM_KEYS], key, Phase::Bubble) {
                    Some(ConfirmKey::Yes) => patch(path),
                    None => Action::Redraw,
                }
            }
            Some(Edit::Remove(_)) => {
                let Some(Edit::Remove(name)) = self.edit.take() else {
                    unreachable!("matched above");
                };
                match lookup(&[PATH_CONFIRM_KEYS], key, Phase::Bubble) {
                    Some(ConfirmKey::Yes) => {
                        let mut list = saved();
                        list.retain(|e| e.name != name);
                        set_providers(list)
                    }
                    None => Action::Redraw,
                }
            }
            Some(Edit::Provider(form)) => {
                if form.step == Step::AutoUpdate {
                    match lookup(&[AUTO_UPDATE_KEYS], key, Phase::Bubble) {
                        Some(AutoUpdateKey::Toggle) => {
                            form.entry.auto_update = !form.entry.auto_update;
                        }
                        Some(AutoUpdateKey::Cancel) => self.edit = None,
                        Some(AutoUpdateKey::Save) => {
                            let Some(Edit::Provider(form)) = self.edit.take() else {
                                unreachable!("matched above");
                            };
                            let mut list = saved();
                            match list.iter_mut().find(|e| e.name == form.entry.name) {
                                Some(e) if !form.new => *e = form.entry,
                                // A taken name: the daemon refuses the duplicate.
                                _ => list.push(form.entry),
                            }
                            return set_providers(list);
                        }
                        None => {}
                    }
                    return Action::Redraw;
                }
                match form.prompt.on_key(key) {
                    PromptKey::Editing => {}
                    PromptKey::Cancel => self.edit = None,
                    PromptKey::Submit => _ = form.advance(),
                }
                Action::Redraw
            }
            None => Action::Ignored,
        }
    }

    /// Moves the cursor to the next selectable row in direction `dir`; false (no move) at
    /// the ends.
    fn move_in(&mut self, items: &[Item], dir: isize) -> bool {
        let mut i = self.cursor as isize + dir;
        while (0..items.len() as isize).contains(&i) {
            if items[i as usize].selectable() {
                self.cursor = i as usize;
                return true;
            }
            i += dir;
        }
        false
    }

    /// Whether a choice row's picker popup is open.
    pub fn picking(&self) -> bool {
        matches!(self.edit, Some(Edit::Pick(_)))
    }

    /// Whether the `?` doc modal is open.
    pub fn doc_open(&self) -> bool {
        self.doc_open
    }

    /// Closes the `?` doc modal (a key or a click).
    pub fn close_doc(&mut self) {
        self.doc_open = false;
    }

    /// Mouse: puts the cursor on row `i`; false for a heading or past the end.
    pub fn select(&mut self, i: usize, daemon: Daemon) -> bool {
        let (_, items) = self.rows(daemon);
        if self.edit.is_none()
            && !self.doc_open
            && items.get(i).is_some_and(|item| item.selectable())
        {
            self.cursor = i;
            true
        } else {
            false
        }
    }

    pub fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        (tui, daemon): (&TuiSettings, Daemon),
        (audio, jobs): (&AudioStatus, &BTreeMap<u64, DownloadJob>),
        hits: &Hits,
        (focused, theme): (bool, &Theme),
    ) {
        hits.push(area, Hit::Pane(Pane::Settings));
        let p = theme.palette;
        let inner = theme.pane(f, area, " Settings ", focused);
        let [_, value_cell] = ratatui::layout::Layout::horizontal(COLUMNS)
            .spacing(1)
            .areas(inner);
        let value_width = usize::from(value_cell.width);
        let (provider_rows, items) = self.rows(daemon);
        // The rows can change under the cursor (a new providers list) before the next key.
        let cursor = if items.get(self.cursor).is_some_and(|i| i.selectable()) {
            self.cursor
        } else {
            usize::MAX
        };
        let heading = |label: &'static str, note: Span<'static>| {
            Row::new([
                Cell::from(Span::styled(label, p.accent.bold())),
                Cell::from(note),
            ])
        };
        let rows = items.iter().enumerate().map(|(i, item)| {
            match *item {
                Item::Heading(label, file) => {
                    return heading(label, Span::styled(file, p.dim));
                }
                Item::ProvidersHeading => {
                    let note = match daemon.settings() {
                        Some(d) if !d.providers_editable => {
                            Span::styled("read-only: the daemon doesn't listen on localhost", p.dim)
                        }
                        Some(d) if d.providers_restart => {
                            Span::styled("restart the daemon to apply", p.warning.bold())
                        }
                        _ => Span::styled("config.toml [[providers]]", p.dim),
                    };
                    return heading("Providers", note);
                }
                _ => {}
            }
            let value = match (item, item.choices(tui, daemon, audio)) {
                (Item::Provider(j), _) => provider_value(&provider_rows[*j], jobs, p),
                (Item::AddProvider, _) => Line::from("a new config entry").style(p.dim),
                (Item::NoProviders, _) => Line::from(match daemon {
                    Daemon::Disconnected => "—",
                    Daemon::Waiting => "…",
                    Daemon::Loaded(_) => "none configured",
                })
                .style(p.dim),
                (_, Some((choices, current))) => {
                    let (start, end) = choice_window(&choices, current, value_width);
                    let mut spans = vec![Span::raw("◂ ")];
                    if start > 0 {
                        spans.push(Span::styled("… ", p.dim));
                    }
                    for (j, c) in choices.iter().enumerate().take(end).skip(start) {
                        if j > start {
                            spans.push(Span::raw("  "));
                        }
                        spans.push(if j == current {
                            Span::styled(format!("[{c}]"), p.highlight.bold())
                        } else {
                            Span::styled(format!(" {c} "), p.dim)
                        });
                    }
                    if end < choices.len() {
                        spans.push(Span::styled(" …", p.dim));
                    }
                    spans.push(Span::raw(" ▸"));
                    Line::from(spans)
                }
                (_, None) => {
                    let text = item.text(tui, daemon, audio);
                    if matches!(*item, Item::Address | Item::Output) || daemon.settings().is_none()
                    {
                        Line::from(text).style(p.dim)
                    } else {
                        Line::from(text)
                    }
                }
            };
            let value = match (&self.edit, i == cursor) {
                // The prompt is drawn over the cell below.
                (Some(Edit::Typing(_)), true) => Line::default(),
                (Some(Edit::Provider(form)), true) if form.step != Step::AutoUpdate => {
                    Line::default()
                }
                (Some(Edit::Provider(form)), true) => Line::from(Span::styled(
                    format!(
                        "{}: auto update ◂ {} ▸",
                        form.entry.name,
                        ON_OFF[usize::from(form.entry.auto_update)]
                    ),
                    p.highlight.bold(),
                )),
                (Some(Edit::Confirm(path)), true) => Line::from(Span::styled(
                    format!("rescan library at {path}? [y/N]"),
                    p.highlight.bold(),
                )),
                (Some(Edit::Remove(name)), true) => Line::from(Span::styled(
                    format!("remove {name} from config.toml? [y/N]"),
                    p.highlight.bold(),
                )),
                _ => value,
            };
            let label = match item {
                Item::Address | Item::NoProviders => {
                    Span::styled(format!("  {}", item.label()), p.dim)
                }
                Item::Provider(j) => Span::raw(format!("  {}", provider_rows[*j].name)),
                _ => Span::raw(format!("  {}", item.label())),
            };
            let row = Row::new([Cell::from(label), Cell::from(value)]);
            if i == cursor && focused && self.edit.is_none() {
                row.style(theme.cursor(true))
            } else {
                row
            }
        });
        let table = Table::new(rows, COLUMNS);
        f.render_widget(table, inner);
        match &self.edit {
            Some(Edit::Typing(prompt)) => self.draw_prompt(f, inner, "", prompt, theme),
            Some(Edit::Provider(form)) if form.step != Step::AutoUpdate => {
                let prefix = match form.step {
                    Step::Name => String::from("name: "),
                    _ => format!("{} {}: ", form.entry.name, form.prompt.label),
                };
                self.draw_prompt(f, inner, &prefix, &form.prompt, theme);
            }
            _ => {}
        }
        let n = items.len() as u16;
        let list = Rect {
            height: inner.height.min(n),
            ..inner
        };
        hits.push(
            list,
            Hit::List {
                list: ListId::Settings,
                first: 0,
            },
        );
        let item = items.get(cursor).copied().unwrap_or(Item::NoProviders);
        if inner.height > n + 1 {
            let help = Rect {
                y: inner.y + n + 1,
                height: 1,
                ..inner
            };
            let row = match item {
                Item::Provider(j) => provider_rows.get(j),
                _ => None,
            };
            let form_help;
            let text = match (&self.edit, item) {
                (Some(Edit::Typing(_)), _) => "⏎ save · Esc cancel · ←/→ move the cursor",
                (Some(Edit::Confirm(_)), _) => {
                    "y rescans the library at the new folder · any key cancels"
                }
                (Some(Edit::Remove(_)), _) => {
                    "y removes the entry (applies after a daemon restart) · any key cancels"
                }
                (Some(Edit::Provider(form)), _) => {
                    let (i, n) = form.progress();
                    form_help = match form.step {
                        Step::AutoUpdate => format!(
                            "{i}/{n} · ←/→ auto update at daemon start · ⏎ save · Esc cancel"
                        ),
                        Step::Args => format!(
                            "{i}/{n} · space-separated, \"quote\" to keep spaces · ⏎ next · Esc cancel"
                        ),
                        _ => format!("{i}/{n} · ⏎ next · Esc cancel"),
                    };
                    form_help.as_str()
                }
                (Some(Edit::Pick(_)), _) => "↑↓ select · ⏎ confirm · Esc cancel",
                (None, item) => match item {
                    Item::Address => "read-only: edit config.toml and restart the daemon",
                    Item::Provider(_) if !editable(daemon) => "u update · read-only here",
                    Item::Provider(_) if row.is_some_and(|r| r.entry.is_none()) => {
                        "u update · a add · built in or removed: can't be edited"
                    }
                    Item::Provider(_) if row.is_some_and(|r| r.info.is_none()) => {
                        "⏎ edit · a add · d remove · runs after a daemon restart"
                    }
                    Item::Provider(_) => "u update · ⏎ edit · a add · d remove",
                    Item::AddProvider => "⏎ add a provider entry (applies after a restart)",
                    _ if item.is_daemon() && daemon.settings().is_none() => {
                        "waiting for the daemon's settings"
                    }
                    Item::LibraryPath | Item::DownloadsSubdir => {
                        "⏎ edit the path (checked by the daemon)"
                    }
                    Item::AgentInstruction => "⏎ edit in the configured external editor",
                    _ => "←/→ change · ⏎ pick from a list · saved at once",
                },
            };
            // D5: every variant ends with the doc modal's key.
            f.render_widget(
                Paragraph::new(format!("{text} · ? help")).style(theme.palette.dim),
                help,
            );
        }
        if let Some(Edit::Pick(cursor)) = &self.edit
            && let Some((choices, current)) = item.choices(tui, daemon, audio)
        {
            draw_pick(f, area, item, &choices, current, *cursor, theme);
        }
        if self.doc_open {
            draw_doc(f, area, item, theme);
        }
    }
}

/// The range `start..end` of `choices` to draw inline in `width` cells: the current one,
/// then its neighbours (right first) while they fit, counting the `◂ `/` ▸` arrows, the
/// two-cell gaps and a `… ` marker on each cut side. At least the current one.
fn choice_window(choices: &[String], current: usize, width: usize) -> (usize, usize) {
    let w = |j: usize| choices[j].chars().count() + 2;
    let fits = |start: usize, end: usize| {
        let items: usize = (start..end).map(w).sum::<usize>() + 2 * (end - start - 1);
        let marks = 2 * usize::from(start > 0) + 2 * usize::from(end < choices.len());
        4 + items + marks <= width
    };
    let (mut start, mut end) = (current, current + 1);
    loop {
        if end < choices.len() && fits(start, end + 1) {
            end += 1;
        } else if start > 0 && fits(start - 1, end) {
            start -= 1;
        } else {
            return (start, end);
        }
    }
}

/// The picker popup of a choice row: every value, `cursor` highlighted, the current one
/// marked; centered over `area`, clamped (cut at the bottom when it doesn't fit).
fn draw_pick(
    f: &mut Frame,
    area: Rect,
    item: Item,
    choices: &[String],
    current: usize,
    cursor: usize,
    theme: &Theme,
) {
    use ratatui::layout::{Flex, Layout};
    let title = format!(" {} (Esc cancels) ", item.label());
    let longest = choices
        .iter()
        .map(|c| c.chars().count() + 10)
        .max()
        .unwrap_or(0);
    let width = (longest.max(title.chars().count() + 2) as u16 + 2).min(area.width);
    let height = (choices.len() as u16 + 2).min(area.height);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(r);
    let inner = theme.floating(f, area, r, &title);
    let lines: Vec<Line> = choices
        .iter()
        .enumerate()
        .map(|(j, c)| {
            let marker = if j == current { " · current" } else { "" };
            let line = Line::from(format!("{c}{marker}"));
            if j == cursor {
                line.style(theme.cursor(true))
            } else {
                line
            }
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}

/// The `?` modal (spec 035 D3): a centered popup over `area` with `item`'s doc, values,
/// file and keys, clamped to `area` (cut at the bottom when it doesn't fit).
fn draw_doc(f: &mut Frame, area: Rect, item: Item, theme: &Theme) {
    use ratatui::layout::{Flex, Layout};
    let width = 74.min(area.width);
    // Border plus one cell of padding each side.
    let text_width = usize::from(width.saturating_sub(4)).max(1);
    let label = theme.palette.accent.bold();
    let mut lines: Vec<Line> = super::wrap(item.doc(), text_width)
        .into_iter()
        .map(Line::raw)
        .collect();
    lines.push(Line::raw(""));
    for (name, value) in [
        ("Values: ", item.values()),
        ("Stored in: ", item.stored()),
        ("Keys: ", item.keys()),
    ] {
        // The label takes the first line's start; wrapped lines are indented under it.
        let indent = name.chars().count();
        let wrapped = super::wrap(value, text_width.saturating_sub(indent).max(1));
        for (j, l) in wrapped.into_iter().enumerate() {
            let head = if j == 0 {
                Span::styled(name, label)
            } else {
                Span::raw(" ".repeat(indent))
            };
            lines.push(Line::from(vec![head, Span::raw(l)]));
        }
    }
    lines.push(Line::raw(""));
    lines.push(
        theme
            .hints(&[("?", "all key help"), ("any key", "closes")])
            .centered(),
    );
    let height = (lines.len() as u16 + 2).min(area.height);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(r);
    let inner = theme.floating(f, area, r, &format!(" {} ", item.label()));
    let inner = inner.inner(ratatui::layout::Margin::new(1, 0));
    f.render_widget(Paragraph::new(lines), inner);
}

impl Settings {
    /// The text prompt over the cursor row's value cell after `prefix`, scrolled so the
    /// text cursor shows.
    fn draw_prompt(
        &self,
        f: &mut Frame,
        inner: Rect,
        prefix: &str,
        prompt: &Prompt,
        theme: &Theme,
    ) {
        let y = inner.y + self.cursor as u16;
        if y >= inner.bottom() {
            return;
        }
        let [_, cell] = ratatui::layout::Layout::horizontal(COLUMNS)
            .spacing(1)
            .areas(Rect {
                y,
                height: 1,
                ..inner
            });
        let pre = (prefix.chars().count() as u16).min(cell.width);
        f.render_widget(
            Paragraph::new(prefix.to_owned()).style(theme.palette.highlight.bold()),
            cell,
        );
        let cell = Rect {
            x: cell.x + pre,
            width: cell.width - pre,
            ..cell
        };
        let width = usize::from(cell.width);
        if width == 0 {
            return;
        }
        let skip = (prompt.cursor() + 1).saturating_sub(width);
        let text: String = prompt.text.chars().skip(skip).take(width).collect();
        f.render_widget(
            Paragraph::new(text).style(theme.palette.highlight.underlined()),
            cell,
        );
        f.set_cursor_position(Position::new(cell.x + (prompt.cursor() - skip) as u16, y));
    }
}

impl Settings {
    /// [`Settings::on_key`] with the shared state from `ctx`.
    fn ctx_key(&mut self, key: KeyEvent, ctx: &mut Ctx) -> Action {
        self.set_audio(&ctx.store.audio);
        let daemon = crate::app::settings_rows(&ctx.store.conn, ctx.daemon);
        self.on_key(key, ctx.settings, daemon)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsKey {
    Up,
    Down,
    Top,
    Bottom,
    Prev,
    Next,
    /// `⏎`: pick a value from a list, or edit a path.
    Enter,
    /// `?`: the cursor row's doc modal (spec 035 D2).
    Doc,
    /// `u`: update the cursor row's provider.
    Update,
    /// `a`: add a provider entry (Providers rows).
    Add,
    /// `d`: remove the cursor row's provider entry.
    Remove,
}

/// The Settings pane's table (help section `Settings`); none with Ctrl or Alt.
pub const SETTINGS_KEYS: &[Binding<SettingsKey>] = &[
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Up), SettingsKey::Up),
            (KeyPat::plain(KeyCode::Down), SettingsKey::Down),
            (KeyPat::plain(KeyCode::Char('g')), SettingsKey::Top),
            (KeyPat::plain(KeyCode::Home), SettingsKey::Top),
            (KeyPat::plain(KeyCode::Char('G')), SettingsKey::Bottom),
            (KeyPat::plain(KeyCode::End), SettingsKey::Bottom),
        ],
        keys: "↑↓  g G",
        help: "select a setting",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::plain(KeyCode::Left), SettingsKey::Prev),
            (KeyPat::plain(KeyCode::Right), SettingsKey::Next),
        ],
        keys: "←  →",
        help: "previous / next value (saved)",
        bar: Some("change"),
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Enter), SettingsKey::Enter)],
        keys: "⏎",
        help: "pick a value from a list; edit a folder path",
        bar: Some("pick/edit"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('?')), SettingsKey::Doc)],
        keys: "?",
        help: "this setting's doc",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('u')), SettingsKey::Update)],
        keys: "u",
        help: "update the provider (Providers rows)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('a')), SettingsKey::Add)],
        keys: "a",
        help: "add a provider entry (Providers rows; after a daemon restart)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::plain(KeyCode::Char('d')), SettingsKey::Remove)],
        keys: "d",
        help: "remove a provider entry (asks first; after a daemon restart)",
        bar: None,
    },
];

/// The auto update step of the provider form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoUpdateKey {
    Toggle,
    Save,
    Cancel,
}

/// The provider form's last step (no help section: the help line says it).
pub const AUTO_UPDATE_KEYS: &[Binding<AutoUpdateKey>] = &[
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Left), AutoUpdateKey::Toggle),
            (KeyPat::any(KeyCode::Right), AutoUpdateKey::Toggle),
            (KeyPat::any(KeyCode::Char(' ')), AutoUpdateKey::Toggle),
        ],
        keys: "←  →",
        help: "auto update on / off",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), AutoUpdateKey::Save)],
        keys: "⏎",
        help: "save the entry",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), AutoUpdateKey::Cancel)],
        keys: "Esc",
        help: "cancel",
        bar: None,
    },
];

/// The doc modal's key (spec 035 D4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKey {
    Help,
}

/// The doc modal's table (no help section: its footer says it): `?` opens the key help,
/// any other key just closes.
pub const DOC_KEYS: &[Binding<DocKey>] = &[Binding {
    pats: &[(KeyPat::any(KeyCode::Char('?')), DocKey::Help)],
    keys: "?",
    help: "close and show all key help (any other key closes)",
    bar: None,
}];

/// The library path confirm's key (spec 024 `SettingsEdit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKey {
    Yes,
}

/// The library path confirm's table (no help section: the row says it).
pub const PATH_CONFIRM_KEYS: &[Binding<ConfirmKey>] = &[Binding {
    pats: &[
        (KeyPat::any(KeyCode::Char('y')), ConfirmKey::Yes),
        (KeyPat::any(KeyCode::Char('Y')), ConfirmKey::Yes),
    ],
    keys: "y",
    help: "change the library path (any other key cancels)",
    bar: None,
}];

/// The Settings pane (spec 024 `Pane`); while a text edit is open [`SettingsEdit`] has the
/// keys.
impl KeyLayer for Settings {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        self.ctx_key(key, ctx).or_pass()
    }

    fn child(&self) -> Option<LayerId> {
        if self.doc_open {
            Some(LayerId::SettingsDoc)
        } else {
            self.edit.is_some().then_some(LayerId::SettingsEdit)
        }
    }
}

/// The Settings pane's open doc modal (spec 035 `SettingsDoc`): every key closes it; `?`
/// then opens the key help.
pub struct SettingsDoc<'a>(pub &'a mut Settings);

impl KeyLayer for SettingsDoc<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.close_doc();
        Flow::Handled(match lookup(&[DOC_KEYS], key, Phase::Bubble) {
            Some(DocKey::Help) => Action::OpenHelp,
            None => Action::Redraw,
        })
    }
}

/// The Settings pane's open text edit or library confirm (spec 024 `SettingsEdit`): it
/// takes every key.
pub struct SettingsEdit<'a>(pub &'a mut Settings);

impl KeyLayer for SettingsEdit<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.ctx_key(key, ctx).or_block()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn daemon_settings(lyrics: bool) -> yamp_proto::Settings {
        yamp_proto::Settings {
            library_path: "/music".into(),
            downloads_subdir: "downloads".into(),
            volume: 80,
            lyrics_auto_fetch: lyrics,
            bind: "127.0.0.1".into(),
            port: 7700,
            output_device: None,
            agent_instruction: String::new(),
            reserve_db: 6.0,
            providers: vec![],
            providers_started: vec![],
            providers_editable: true,
            providers_restart: false,
        }
    }

    /// The rows without providers (the same count whether or not `+ add` shows).
    fn rows() -> Vec<Item> {
        items(&[], Daemon::Disconnected)
    }

    fn at(item: Item) -> Settings {
        Settings {
            cursor: rows().iter().position(|i| *i == item).unwrap(),
            ..Settings::default()
        }
    }

    impl Settings {
        fn item(&self, daemon: Daemon) -> Item {
            self.rows(daemon).1[self.cursor]
        }
    }

    #[test]
    fn arrows_clamp_and_enter_picks() {
        let mut v = at(Item::SpectrumFps);
        let mut s = TuiSettings {
            spectrum_fps: 10,
            ..TuiSettings::default()
        };
        let d = Daemon::Waiting;
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
        assert_eq!(s.spectrum_fps, 10, "no value before the first");
        assert_eq!(
            v.on_key(key(KeyCode::Right), &mut s, d),
            Action::SettingsChanged
        );
        assert_eq!(s.spectrum_fps, 20);
        v.on_key(key(KeyCode::Right), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), Action::Redraw);
        assert_eq!(s.spectrum_fps, 30);
        // Enter opens the picker on the current value; nothing changes until ⏎.
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert!(v.picking());
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(s.spectrum_fps, 30, "moving in the picker doesn't save");
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, d),
            Action::SettingsChanged
        );
        assert!(!v.picking());
        assert_eq!(s.spectrum_fps, 20);
        // Esc cancels; ⏎ on the current value changes nothing.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Esc), &mut s, d), Action::Redraw);
        assert!(!v.picking());
        assert_eq!(s.spectrum_fps, 20);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert_eq!(s.spectrum_fps, 20);
    }

    #[test]
    fn peak_rows_step_through_their_ms_choices() {
        let mut s = TuiSettings::default();
        let d = Daemon::Waiting;
        let mut v = at(Item::PeakHold);
        assert_eq!(
            v.on_key(key(KeyCode::Left), &mut s, d),
            Action::SettingsChanged
        );
        assert_eq!(s.peak_hold_ms, 300);
        let mut v = at(Item::PeakFall);
        v.on_key(key(KeyCode::Right), &mut s, d);
        assert_eq!(s.peak_fall_ms, 1000);
        assert_eq!(
            Item::PeakFall.choices(&s, d, &AudioStatus::default()),
            Some((
                [
                    "250 ms", "500 ms", "750 ms", "1000 ms", "1500 ms", "2000 ms"
                ]
                .map(String::from)
                .to_vec(),
                3
            ))
        );
    }

    #[test]
    fn choice_window_fits_around_the_current_value() {
        let c: Vec<String> = ["a", "bb", "c", "dd", "e"].map(String::from).to_vec();
        // Everything: 4 arrows + 3+4+3+4+3 + 4 gaps * 2 = 29.
        assert_eq!(choice_window(&c, 2, 29), (0, 5));
        // One short: cut on the right first is tried, then the left.
        assert_eq!(choice_window(&c, 0, 28), (0, 4));
        assert_eq!(choice_window(&c, 4, 28), (1, 5));
        // Too narrow for anything else: the current one alone.
        assert_eq!(choice_window(&c, 3, 3), (3, 4));
    }

    #[test]
    fn enter_on_output_device_opens_the_output_popup() {
        let mut v = at(Item::OutputDevice);
        let mut s = TuiSettings::default();
        let on = daemon_settings(true);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, Daemon::Loaded(&on)),
            Action::OpenOutput
        );
        assert!(!v.picking());
    }

    #[test]
    fn cursor_skips_headings() {
        let mut v = Settings::default();
        let mut s = TuiSettings::default();
        let d = Daemon::Disconnected;
        assert_eq!(v.item(d), Item::LibraryPath, "starts past the heading");
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.item(d), Item::LibraryPath, "the heading isn't selectable");
        for _ in 0..4 {
            v.on_key(key(KeyCode::Down), &mut s, d);
        }
        assert_eq!(v.item(d), Item::Address);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.item(d), Item::OutputDevice);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.item(d), Item::Output);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.item(d), Item::EqReserve);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.item(d), Item::SpectrumFps);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.item(d), Item::EqReserve);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.item(d), Item::Output);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.item(d), Item::OutputDevice);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.item(d), Item::Address);
        v.on_key(key(KeyCode::Char('g')), &mut s, d);
        assert_eq!(v.item(d), Item::LibraryPath);
        v.on_key(key(KeyCode::Char('G')), &mut s, d);
        assert_eq!(v.item(d), Item::Palette);

        assert!(!v.select(0, d), "heading");
        assert!(!v.select(9, d), "heading");
        assert!(!v.select(10, d), "no providers");
        assert!(!v.select(rows().len(), d));
        assert!(v.select(3, d));
        assert_eq!(v.item(d), Item::AutoLyrics);
    }

    #[test]
    fn lyrics_toggle_sends_a_patch() {
        let mut v = at(Item::AutoLyrics);
        let mut s = TuiSettings::default();
        let on = daemon_settings(true);
        let patch = |b| {
            Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: Some(b),
                output_device: None,
                agent_instruction: None,
                reserve_db: None,
                providers: None,
            })
        };
        let d = Daemon::Loaded(&on);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), Action::Redraw);
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), patch(false));
        // The picker opens on the current value (on); ↑ then ⏎ picks off.
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), patch(false));
        let off = daemon_settings(false);
        let d = Daemon::Loaded(&off);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), patch(true));
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
    }

    #[test]
    fn output_device_sends_the_device_id() {
        let mut v = at(Item::OutputDevice);
        v.audio.devices = vec![yamp_proto::AudioDevice {
            id: "alsa:hw:1".into(),
            name: "USB DAC".into(),
        }];
        let mut s = TuiSettings::default();
        let patch = |id: Option<&str>| {
            Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: Some(id.map(str::to_string)),
                agent_instruction: None,
                reserve_db: None,
                providers: None,
            })
        };
        let default = daemon_settings(true);
        let d = Daemon::Loaded(&default);
        assert_eq!(
            v.on_key(key(KeyCode::Right), &mut s, d),
            patch(Some("alsa:hw:1"))
        );
        // A legacy name-valued setting selects the same row; Left goes back to default.
        v.audio.requested = Some("USB DAC".into());
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), patch(None));
        // A stored device missing from the list shows as default; Left still clears it.
        v.audio.requested = Some("alsa:gone".into());
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), patch(None));
        // Nothing stored: default is already the value.
        v.audio.requested = None;
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
    }

    #[test]
    fn eq_reserve_steps_in_whole_db() {
        let mut v = at(Item::EqReserve);
        let mut s = TuiSettings::default();
        let patch = |db: f32| {
            Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: None,
                agent_instruction: None,
                reserve_db: Some(db),
                providers: None,
            })
        };
        let mut set = daemon_settings(true);
        let d = Daemon::Loaded(&set);
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), patch(5.0));
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), patch(7.0));
        // The picker opens on 6 dB; ↑ ⏎ picks 5.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), patch(5.0));
        // Clamped at both ends; a fractional value rounds to the nearest step.
        set.reserve_db = 0.0;
        let d = Daemon::Loaded(&set);
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
        set.reserve_db = 12.0;
        let d = Daemon::Loaded(&set);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), Action::Redraw);
        set.reserve_db = 3.4;
        let d = Daemon::Loaded(&set);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), patch(4.0));
    }

    #[test]
    fn agent_instruction_opens_external_editor() {
        let mut v = at(Item::AgentInstruction);
        let mut s = TuiSettings::default();
        let daemon = daemon_settings(true);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, Daemon::Loaded(&daemon),),
            Action::EditAgentInstruction
        );
    }

    #[test]
    fn no_daemon_change_without_values() {
        let mut s = TuiSettings::default();
        for item in [Item::AutoLyrics, Item::LibraryPath, Item::Address] {
            let mut v = at(item);
            for d in [Daemon::Disconnected, Daemon::Waiting] {
                for k in [KeyCode::Left, KeyCode::Right, KeyCode::Enter] {
                    assert_eq!(v.on_key(key(k), &mut s, d), Action::Redraw, "{item:?}");
                }
            }
        }
        // The read-only row doesn't change with values either.
        let on = daemon_settings(true);
        let mut v = at(Item::Address);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, Daemon::Loaded(&on)),
            Action::Redraw
        );
    }

    fn type_str(v: &mut Settings, s: &mut TuiSettings, d: Daemon, text: &str) {
        for c in text.chars() {
            assert_eq!(v.on_key(key(KeyCode::Char(c)), s, d), Action::Redraw);
        }
    }

    fn path_patch(library: Option<&str>, downloads: Option<&str>) -> Action {
        Action::DaemonSetting(Method::SettingsSet {
            library_path: library.map(Into::into),
            downloads_subdir: downloads.map(Into::into),
            volume: None,
            lyrics_auto_fetch: None,
            output_device: None,
            agent_instruction: None,
            reserve_db: None,
            providers: None,
        })
    }

    #[test]
    fn path_edit_sends_and_cancels() {
        let mut v = at(Item::DownloadsSubdir);
        let mut s = TuiSettings::default();
        let set = daemon_settings(true);
        let d = Daemon::Loaded(&set);
        // ←/→ do nothing on a path row.
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
        assert!(!v.child().is_some());

        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert!(v.child().is_some());
        // Global keys are text now, ←/→ move the text cursor.
        assert!(!v.select(3, d), "no mouse row change while editing");
        type_str(&mut v, &mut s, d, "/new");
        v.on_key(key(KeyCode::Left), &mut s, d);
        type_str(&mut v, &mut s, d, "s");
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, d),
            path_patch(None, Some("downloads/nesw"))
        );
        assert!(!v.child().is_some());

        // Unchanged → nothing; Esc cancels.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert!(!v.child().is_some());
        v.on_key(key(KeyCode::Enter), &mut s, d);
        type_str(&mut v, &mut s, d, "x");
        assert_eq!(v.on_key(key(KeyCode::Esc), &mut s, d), Action::Redraw);
        assert!(!v.child().is_some());

        // No values: no edit.
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, Daemon::Waiting),
            Action::Redraw
        );
        assert!(!v.child().is_some());
    }

    #[test]
    fn library_path_asks_first() {
        let mut v = at(Item::LibraryPath);
        let mut s = TuiSettings::default();
        let set = daemon_settings(true);
        let d = Daemon::Loaded(&set);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut s,
            d,
        );
        type_str(&mut v, &mut s, d, "/other");
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert!(v.child().is_some(), "asking");
        assert_eq!(v.on_key(key(KeyCode::Char('n')), &mut s, d), Action::Redraw);
        assert!(!v.child().is_some());

        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut s,
            d,
        );
        type_str(&mut v, &mut s, d, "/other");
        v.on_key(key(KeyCode::Enter), &mut s, d);
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, d),
            Action::Redraw,
            "default no"
        );
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            &mut s,
            d,
        );
        type_str(&mut v, &mut s, d, "/other");
        v.on_key(key(KeyCode::Enter), &mut s, d);
        assert_eq!(
            v.on_key(key(KeyCode::Char('y')), &mut s, d),
            path_patch(Some("/other"), None)
        );
        assert!(!v.child().is_some());
    }

    #[test]
    fn question_mark_opens_the_doc_and_is_text_in_an_edit() {
        let mut v = at(Item::Editor);
        let mut s = TuiSettings::default();
        let d = Daemon::Waiting;
        assert_eq!(v.on_key(key(KeyCode::Char('?')), &mut s, d), Action::Redraw);
        assert_eq!(v.child(), Some(LayerId::SettingsDoc));
        assert!(
            !v.select(3, Daemon::Waiting),
            "no row clicks under the modal"
        );
        v.close_doc();
        assert_eq!(v.child(), None);

        // In an open edit `?` is typed.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        type_str(&mut v, &mut s, d, "?");
        assert_eq!(v.child(), Some(LayerId::SettingsEdit));
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, d),
            Action::SettingsChanged
        );
        assert_eq!(s.editor, "?");
    }

    #[test]
    fn every_setting_has_a_doc() {
        let mut all = rows();
        all.extend([Item::Provider(0), Item::AddProvider]);
        for item in all.iter().filter(|i| i.selectable()) {
            assert!(!item.doc().is_empty(), "{item:?}");
            assert!(!item.values().is_empty(), "{item:?}");
            assert!(!item.stored().is_empty(), "{item:?}");
        }
    }

    fn entry(name: &str, command: &str) -> ProviderEntry {
        ProviderEntry {
            name: name.into(),
            command: command.into(),
            args: vec![],
            auto_update: true,
        }
    }

    fn info(name: &str) -> ProviderInfo {
        ProviderInfo {
            name: name.into(),
            available: true,
            ..ProviderInfo::default()
        }
    }

    /// Running: `emb` (embedded), `ext` (started, unchanged), `gone` (removed),
    /// `edited` (changed); saved only: `new`.
    fn provider_settings() -> yamp_proto::Settings {
        let mut d = daemon_settings(true);
        d.providers_started = vec![
            entry("ext", "/x"),
            entry("gone", "/g"),
            entry("edited", "/e"),
        ];
        d.providers = vec![
            entry("ext", "/x"),
            entry("edited", "/e2"),
            entry("new", "/n"),
        ];
        d.providers_restart = true;
        d
    }

    fn with_providers() -> Settings {
        let mut v = Settings::default();
        v.set_providers(&["emb", "ext", "gone", "edited"].map(info));
        v
    }

    /// The view with the cursor on provider row `name`.
    fn on_provider(name: &str, d: Daemon) -> Settings {
        let mut v = with_providers();
        let (rows, items) = v.rows(d);
        let i = rows.iter().position(|r| r.name == name).unwrap();
        v.cursor = items
            .iter()
            .position(|it| *it == Item::Provider(i))
            .unwrap();
        v
    }

    #[test]
    fn provider_rows_merge_running_and_saved() {
        let set = provider_settings();
        let d = Daemon::Loaded(&set);
        let rows = with_providers().rows(d).0;
        let view: Vec<_> = rows
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    r.info.is_some(),
                    r.entry.is_some(),
                    r.embedded,
                    r.pending,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("emb", true, false, true, None),
                ("ext", true, true, false, None),
                ("gone", true, false, false, Some("removed after restart")),
                ("edited", true, true, false, Some("changed after restart")),
                ("new", false, true, false, Some("after restart")),
            ]
        );
        // Without settings: only the running providers, none editable or embedded.
        let rows = with_providers().rows(Daemon::Waiting).0;
        assert_eq!(rows.len(), 4);
        assert!(
            rows.iter()
                .all(|r| r.entry.is_none() && !r.embedded && r.pending.is_none())
        );
        // `+ add` only while editable.
        let (_, items) = with_providers().rows(d);
        assert!(items.contains(&Item::AddProvider));
        let mut ro = set.clone();
        ro.providers_editable = false;
        let (_, items) = with_providers().rows(Daemon::Loaded(&ro));
        assert!(!items.contains(&Item::AddProvider) && !items.contains(&Item::NoProviders));
    }

    #[test]
    fn provider_value_shows_state_jobs_and_marks() {
        let job = |id, provider: &str, state| {
            (
                id,
                DownloadJob {
                    id,
                    provider: provider.into(),
                    track: yamp_proto::RemoteTrack {
                        id: "t".into(),
                        title: "t".into(),
                        uploader: None,
                        duration_ms: None,
                        url: None,
                    },
                    state,
                    progress: Default::default(),
                    path: None,
                    error: None,
                },
            )
        };
        let jobs: BTreeMap<_, _> = [
            job(1, "ext", DownloadState::Running),
            job(2, "ext", DownloadState::Queued),
            job(3, "ext", DownloadState::Queued),
            job(4, "ext", DownloadState::Done),
            job(5, "other", DownloadState::Running),
        ]
        .into();
        let text =
            |row: &ProviderRow| provider_value(row, &jobs, &crate::theme::TERMINAL).to_string();
        let mut row = ProviderRow {
            name: "ext".into(),
            info: Some(ProviderInfo {
                version: Some("1.2".into()),
                ..info("ext")
            }),
            entry: None,
            embedded: true,
            pending: None,
        };
        assert_eq!(text(&row), "1.2 available · 1 running, 2 queued · built in");
        // States take the palette's roles.
        let g = &crate::theme::GRAPHITE;
        let line = provider_value(&row, &jobs, g);
        assert_eq!(line.spans[0].style, g.dim);
        assert_eq!(line.spans[1].style, g.success);
        let i = row.info.as_mut().unwrap();
        i.update = Some(yamp_proto::ProviderUpdate {
            running: true,
            progress: yamp_proto::DownloadProgress {
                percent: Some(42.0),
                ..Default::default()
            },
            error: None,
        });
        assert!(text(&row).starts_with("1.2 updating 42%"), "{}", text(&row));
        let i = row.info.as_mut().unwrap();
        i.update = Some(yamp_proto::ProviderUpdate {
            running: false,
            progress: Default::default(),
            error: Some("no network".into()),
        });
        assert!(text(&row).contains("update failed: no network"));
        let i = row.info.as_mut().unwrap();
        i.update = None;
        i.available = false;
        i.message = Some("tool missing".into());
        assert!(text(&row).contains("unavailable: tool missing"));
        row.name = "new".into();
        row.info = None;
        row.embedded = false;
        row.pending = Some("after restart");
        assert_eq!(text(&row), "not running · after restart");
    }

    #[test]
    fn args_split_and_join() {
        assert_eq!(
            split_args(r#"  -v  --dir "/a b" "" x"#),
            ["-v", "--dir", "/a b", "", "x"]
        );
        assert!(split_args("   ").is_empty());
        let args: Vec<String> = ["-v", "/a b", ""].map(String::from).to_vec();
        assert_eq!(join_args(&args), r#"-v "/a b" """#);
        assert_eq!(split_args(&join_args(&args)), args);
    }

    #[test]
    fn u_updates_a_running_provider() {
        let mut s = TuiSettings::default();
        let set = provider_settings();
        let d = Daemon::Loaded(&set);
        let mut v = on_provider("emb", d);
        assert_eq!(
            v.on_key(key(KeyCode::Char('u')), &mut s, d),
            Action::Command(Method::ProviderUpdate { name: "emb".into() })
        );
        // Not while its update runs, nor for an entry that isn't running.
        v.providers[0].update = Some(yamp_proto::ProviderUpdate {
            running: true,
            ..Default::default()
        });
        assert_eq!(
            v.on_key(key(KeyCode::Char('u')), &mut s, d),
            Action::Ignored
        );
        let mut v = on_provider("new", d);
        assert_eq!(
            v.on_key(key(KeyCode::Char('u')), &mut s, d),
            Action::Ignored
        );
        // Read-only and without settings `u` still works.
        let mut ro = set.clone();
        ro.providers_editable = false;
        for d in [Daemon::Loaded(&ro), Daemon::Waiting] {
            let mut v = on_provider("ext", d);
            assert_eq!(
                v.on_key(key(KeyCode::Char('u')), &mut s, d),
                Action::Command(Method::ProviderUpdate { name: "ext".into() })
            );
        }
        // Off the Providers rows `u`, `a` and `d` fall through.
        let mut v = at(Item::LibraryPath);
        for c in ['u', 'a', 'd'] {
            assert_eq!(
                v.on_key(key(KeyCode::Char(c)), &mut s, d),
                Action::Ignored,
                "{c}"
            );
        }
    }

    fn sent_providers(a: Action) -> Vec<ProviderEntry> {
        match a {
            Action::DaemonSetting(Method::SettingsSet {
                providers: Some(list),
                library_path: None,
                ..
            }) => list,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn enter_edits_a_config_entry() {
        let mut s = TuiSettings::default();
        let set = provider_settings();
        let d = Daemon::Loaded(&set);
        let mut v = on_provider("edited", d);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), Action::Redraw);
        assert_eq!(v.child(), Some(LayerId::SettingsEdit));
        // Command: the old one, replaced.
        for _ in 0..3 {
            v.on_key(key(KeyCode::Backspace), &mut s, d);
        }
        type_str(&mut v, &mut s, d, "/bin/p");
        v.on_key(key(KeyCode::Enter), &mut s, d);
        type_str(&mut v, &mut s, d, r#"-q "a b""#);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        // Auto update: ← turns it off, ⏎ sends the whole list.
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
        let list = sent_providers(v.on_key(key(KeyCode::Enter), &mut s, d));
        assert_eq!(v.child(), None);
        assert_eq!(
            list,
            [
                entry("ext", "/x"),
                ProviderEntry {
                    name: "edited".into(),
                    command: "/bin/p".into(),
                    args: vec!["-q".into(), "a b".into()],
                    auto_update: false,
                },
                entry("new", "/n"),
            ]
        );
        // Esc on any step cancels without sending.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        assert_eq!(v.on_key(key(KeyCode::Esc), &mut s, d), Action::Redraw);
        assert_eq!(v.child(), None);
        // Embedded and removed providers have no entry to edit.
        for name in ["emb", "gone"] {
            let mut v = on_provider(name, d);
            v.on_key(key(KeyCode::Enter), &mut s, d);
            assert_eq!(v.child(), None, "{name}");
            assert_eq!(
                v.on_key(key(KeyCode::Char('d')), &mut s, d),
                Action::Ignored
            );
        }
    }

    #[test]
    fn a_adds_an_entry_and_d_removes_one() {
        let mut s = TuiSettings::default();
        let set = provider_settings();
        let d = Daemon::Loaded(&set);
        let mut v = on_provider("emb", d);
        v.on_key(key(KeyCode::Char('a')), &mut s, d);
        assert_eq!(
            v.item(d),
            Item::AddProvider,
            "the form opens on the + add row"
        );
        // An empty name or command doesn't move on.
        v.on_key(key(KeyCode::Enter), &mut s, d);
        type_str(&mut v, &mut s, d, "loc");
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        type_str(&mut v, &mut s, d, "loc-bin");
        v.on_key(key(KeyCode::Enter), &mut s, d);
        v.on_key(key(KeyCode::Enter), &mut s, d);
        let list = sent_providers(v.on_key(key(KeyCode::Enter), &mut s, d));
        assert_eq!(list.last(), Some(&entry("loc", "loc-bin")));
        assert_eq!(list.len(), 4);

        let mut v = on_provider("ext", d);
        assert_eq!(v.on_key(key(KeyCode::Char('d')), &mut s, d), Action::Redraw);
        assert_eq!(v.on_key(key(KeyCode::Char('n')), &mut s, d), Action::Redraw);
        assert_eq!(v.child(), None, "any other key cancels");
        v.on_key(key(KeyCode::Char('d')), &mut s, d);
        let list = sent_providers(v.on_key(key(KeyCode::Char('y')), &mut s, d));
        assert_eq!(list, [entry("edited", "/e2"), entry("new", "/n")]);
    }

    #[test]
    fn read_only_providers_only_update() {
        let mut s = TuiSettings::default();
        let mut set = provider_settings();
        set.providers_editable = false;
        let d = Daemon::Loaded(&set);
        let mut v = on_provider("ext", d);
        for k in [KeyCode::Enter, KeyCode::Char('d')] {
            v.on_key(key(k), &mut s, d);
            assert_eq!(v.child(), None, "{k:?}");
        }
        assert_eq!(
            v.on_key(key(KeyCode::Char('a')), &mut s, d),
            Action::Ignored
        );
        assert_eq!(v.child(), None);
    }

    #[test]
    fn other_keys_fall_through() {
        let mut v = Settings::default();
        let mut s = TuiSettings::default();
        let d = Daemon::Waiting;
        assert_eq!(
            v.on_key(key(KeyCode::Char('n')), &mut s, d),
            Action::Ignored
        );
        let alt = KeyEvent::new(KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(v.on_key(alt, &mut s, d), Action::Ignored);
        assert_eq!(v.on_key(key(KeyCode::Down), &mut s, d), Action::Redraw);
    }
}
