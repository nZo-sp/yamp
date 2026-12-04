//! Settings section (spec 011 S6, spec 013): two groups of rows, **Daemon** (`config.toml`,
//! via `settings.get`/`settings.set`) and **TUI** (`tui.toml`). Choice rows: `←`/`→` pick
//! the previous / next value, `Enter` the next one (wrapping); TUI values are saved by the
//! app at once, daemon values are sent as a `settings.set` patch. Group headings can't be
//! selected; `Address` is read-only (D9). `Enter` on a path row edits it in place (D6);
//! a changed `Library folder` asks `[y/N]` first (D7).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Position, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use yamp_proto::{AudioOutput, AudioStatus, Method};

use super::Action;
use super::input::{Prompt, PromptKey};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::settings::{FPS_CHOICES, TuiSettings};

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
    OutputDevice,
    Output,
    Editor,
}

const ITEMS: &[Item] = &[
    Item::Heading("Daemon", "config.toml"),
    Item::LibraryPath,
    Item::DownloadsSubdir,
    Item::AutoLyrics,
    Item::AgentInstruction,
    Item::Address,
    Item::OutputDevice,
    Item::Output,
    Item::Heading("TUI", "tui.toml"),
    Item::SpectrumFps,
    Item::Editor,
];

const ON_OFF: [&str; 2] = ["off", "on"];

impl Item {
    fn selectable(self) -> bool {
        !matches!(self, Item::Heading(..))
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
            Item::Editor => "Editor",
            Item::OutputDevice => "Output device",
            Item::Output => "Output",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Item::Heading(..) => "",
            Item::LibraryPath => "absolute; a change rescans the library",
            Item::DownloadsSubdir => "inside the library folder",
            Item::AutoLyrics => "fetch lyrics when a song starts",
            Item::AgentInstruction => "replaces the built-in /llms.txt workflow",
            Item::Address => "edit config.toml + restart",
            Item::SpectrumFps => "live equalizer rate in Now playing",
            Item::Editor => "command; blank uses VISUAL, EDITOR, then vi",
            Item::OutputDevice => "preferred device; default returns to the system default",
            Item::Output => "currently active output",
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
            Item::AutoLyrics => daemon.settings().map(|d| {
                (
                    ON_OFF.iter().map(|s| s.to_string()).collect(),
                    usize::from(d.lyrics_auto_fetch),
                )
            }),
            Item::OutputDevice => daemon.settings().map(|d| {
                let mut choices = vec!["default".to_string()];
                choices.extend(audio.devices.iter().cloned());
                let current = d
                    .output_device
                    .as_ref()
                    .and_then(|name| audio.devices.iter().position(|d| d == name).map(|i| i + 1))
                    .unwrap_or(0);
                (choices, current)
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
            return match &audio.active {
                AudioOutput::Device { name } => name.clone(),
                AudioOutput::Default => "default".into(),
                AudioOutput::Null => "null".into(),
            };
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

    /// Moves a choice row's value `step` choices along; `wrap` = past the end goes round.
    fn step(
        self,
        tui: &mut TuiSettings,
        daemon: Daemon,
        audio: &AudioStatus,
        step: isize,
        wrap: bool,
    ) -> Action {
        let Some((choices, i)) = self.choices(tui, daemon, audio) else {
            return Action::Redraw;
        };
        let n = choices.len() as isize;
        let j = i as isize + step;
        let j = if wrap {
            j.rem_euclid(n)
        } else {
            j.clamp(0, n - 1)
        } as usize;
        if j == i {
            return Action::Redraw;
        }
        match self {
            Item::SpectrumFps => {
                tui.spectrum_fps = FPS_CHOICES[j];
                Action::SettingsChanged
            }
            Item::AutoLyrics => Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: Some(j == 1),
                output_device: None,
                agent_instruction: None,
            }),
            Item::OutputDevice => Action::DaemonSetting(Method::SettingsSet {
                library_path: None,
                downloads_subdir: None,
                volume: None,
                lyrics_auto_fetch: None,
                output_device: Some(if j == 0 {
                    None
                } else {
                    Some(audio.devices[j - 1].clone())
                }),
                agent_instruction: None,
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
}

#[derive(Debug)]
pub struct Settings {
    /// Index into [`ITEMS`]; never a heading.
    cursor: usize,
    edit: Option<Edit>,
    audio: AudioStatus,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cursor: first_selectable(),
            edit: None,
            audio: AudioStatus::default(),
        }
    }
}

const COLUMNS: [Constraint; 3] = [
    Constraint::Length(18),
    Constraint::Fill(1),
    Constraint::Length(38),
];

fn first_selectable() -> usize {
    ITEMS.iter().position(|i| i.selectable()).unwrap_or(0)
}

fn last_selectable() -> usize {
    ITEMS.iter().rposition(|i| i.selectable()).unwrap_or(0)
}

impl Settings {
    /// `↑`/`↓`/`g`/`G` select, `←`/`→`/`Enter` change a choice row: a TUI one changes
    /// `tui` (→ [`Action::SettingsChanged`]), a daemon one asks for a `settings.set`
    /// (→ [`Action::DaemonSetting`]; nothing while `daemon` has no values).
    pub fn set_audio(&mut self, audio: &AudioStatus) {
        self.audio = audio.clone();
    }

    pub fn on_key(&mut self, key: KeyEvent, tui: &mut TuiSettings, daemon: Daemon) -> Action {
        if self.edit.is_some() {
            return self.edit_key(key, tui, daemon);
        }
        let Some(k) = lookup(&[SETTINGS_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        let item = ITEMS[self.cursor];
        match k {
            SettingsKey::Up => self.move_to(-1),
            SettingsKey::Down => self.move_to(1),
            SettingsKey::Top => self.cursor = first_selectable(),
            SettingsKey::Bottom => self.cursor = last_selectable(),
            SettingsKey::Prev => return item.step(tui, daemon, &self.audio, -1, false),
            SettingsKey::Next => return item.step(tui, daemon, &self.audio, 1, false),
            SettingsKey::Enter => match (item, daemon.settings()) {
                (Item::LibraryPath | Item::DownloadsSubdir, Some(_)) => {
                    let text = item.text(tui, daemon, &self.audio);
                    self.edit = Some(Edit::Typing(Prompt::new(item.label(), text)));
                }
                (Item::AgentInstruction, Some(_)) => return Action::EditAgentInstruction,
                (Item::Editor, _) => {
                    self.edit = Some(Edit::Typing(Prompt::new(item.label(), tui.editor.clone())));
                }
                _ => return item.step(tui, daemon, &self.audio, 1, true),
            },
        }
        Action::Redraw
    }

    fn edit_key(&mut self, key: KeyEvent, tui: &mut TuiSettings, daemon: Daemon) -> Action {
        let item = ITEMS[self.cursor];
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
            Some(Edit::Confirm(_)) => {
                let Some(Edit::Confirm(path)) = self.edit.take() else {
                    unreachable!("matched above");
                };
                match lookup(&[PATH_CONFIRM_KEYS], key, Phase::Bubble) {
                    Some(ConfirmKey::Yes) => patch(path),
                    None => Action::Redraw,
                }
            }
            None => Action::Ignored,
        }
    }

    /// Moves the cursor to the next selectable row in direction `dir` (stays at the ends).
    fn move_to(&mut self, dir: isize) {
        let mut i = self.cursor as isize + dir;
        while (0..ITEMS.len() as isize).contains(&i) {
            if ITEMS[i as usize].selectable() {
                self.cursor = i as usize;
                return;
            }
            i += dir;
        }
    }

    /// Mouse: puts the cursor on row `i`; false for a heading or past the end.
    pub fn select(&mut self, i: usize) -> bool {
        if self.edit.is_none() && ITEMS.get(i).is_some_and(|item| item.selectable()) {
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
        audio: &AudioStatus,
        hits: &Hits,
        focused: bool,
    ) {
        hits.push(area, Hit::Pane(Pane::Settings));
        let block = super::pane_block(" Settings ", focused);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let rows = ITEMS.iter().enumerate().map(|(i, item)| {
            if !item.selectable() {
                let file = match item {
                    Item::Heading(_, file) => *file,
                    _ => "",
                };
                return Row::new([
                    Cell::from(Span::styled(
                        item.label(),
                        Style::new().fg(Color::Cyan).bold(),
                    )),
                    Cell::from(Span::styled(file, Style::new().dim())),
                ]);
            }
            let value = match item.choices(tui, daemon, audio) {
                Some((choices, current)) => {
                    let mut spans = vec![Span::raw("◂ ")];
                    for (j, c) in choices.iter().enumerate() {
                        if j > 0 {
                            spans.push(Span::raw("  "));
                        }
                        spans.push(if j == current {
                            Span::styled(format!("[{c}]"), Style::new().fg(Color::Yellow).bold())
                        } else {
                            Span::styled(format!(" {c} "), Style::new().dim())
                        });
                    }
                    spans.push(Span::raw(" ▸"));
                    Line::from(spans)
                }
                None => {
                    let text = item.text(tui, daemon, audio);
                    if matches!(*item, Item::Address | Item::Output) || daemon.settings().is_none()
                    {
                        Line::from(text).dim()
                    } else {
                        Line::from(text)
                    }
                }
            };
            let value = match (&self.edit, i == self.cursor) {
                // The prompt is drawn over the cell below.
                (Some(Edit::Typing(_)), true) => Line::default(),
                (Some(Edit::Confirm(path)), true) => Line::from(Span::styled(
                    format!("rescan library at {path}? [y/N]"),
                    Style::new().fg(Color::Yellow).bold(),
                )),
                _ => value,
            };
            let label = if *item == Item::Address {
                Span::styled(format!("  {}", item.label()), Style::new().dim())
            } else {
                Span::raw(format!("  {}", item.label()))
            };
            let row = Row::new([
                Cell::from(label),
                Cell::from(value),
                Cell::from(Span::styled(item.about(), Style::new().dim())),
            ]);
            if i == self.cursor && focused && self.edit.is_none() {
                row.reversed()
            } else {
                row
            }
        });
        let table = Table::new(rows, COLUMNS);
        f.render_widget(table, inner);
        if let Some(Edit::Typing(prompt)) = &self.edit {
            self.draw_prompt(f, inner, prompt);
        }
        let n = ITEMS.len() as u16;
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
        if inner.height > n + 1 {
            let help = Rect {
                y: inner.y + n + 1,
                height: 1,
                ..inner
            };
            let item = ITEMS[self.cursor];
            let text = match (&self.edit, item) {
                (Some(Edit::Typing(_)), _) => "⏎ save · Esc cancel · ←/→ move the cursor",
                (Some(Edit::Confirm(_)), _) => {
                    "y rescans the library at the new folder · any key cancels"
                }
                (None, item) => match item {
                    Item::Address => "read-only: edit config.toml and restart the daemon",
                    _ if item.is_daemon() && daemon.settings().is_none() => {
                        "waiting for the daemon's settings"
                    }
                    Item::LibraryPath | Item::DownloadsSubdir => {
                        "⏎ edit the path (checked by the daemon)"
                    }
                    Item::AgentInstruction => "⏎ edit in the configured external editor",
                    _ => "←/→ change · ⏎ next value · saved at once",
                },
            };
            f.render_widget(Paragraph::new(text).dim(), help);
        }
    }
}

impl Settings {
    /// The path prompt over the cursor row's value cell, scrolled so the text cursor shows.
    fn draw_prompt(&self, f: &mut Frame, inner: Rect, prompt: &Prompt) {
        let y = inner.y + self.cursor as u16;
        if y >= inner.bottom() {
            return;
        }
        let [_, cell, _] = ratatui::layout::Layout::horizontal(COLUMNS)
            .spacing(1)
            .areas(Rect {
                y,
                height: 1,
                ..inner
            });
        let width = usize::from(cell.width);
        if width == 0 {
            return;
        }
        let skip = (prompt.cursor() + 1).saturating_sub(width);
        let text: String = prompt.text.chars().skip(skip).take(width).collect();
        f.render_widget(
            Paragraph::new(text).style(Style::new().fg(Color::Yellow).underlined()),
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
    /// `⏎`: next value, wrapping, or edit a path.
    Enter,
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
        help: "next value, wrapping; edit a folder path",
        bar: Some("next/edit"),
    },
];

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
        self.edit.is_some().then_some(LayerId::SettingsEdit)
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
        }
    }

    fn at(item: Item) -> Settings {
        Settings {
            cursor: ITEMS.iter().position(|i| *i == item).unwrap(),
            edit: None,
            audio: AudioStatus::default(),
        }
    }

    #[test]
    fn arrows_clamp_and_enter_wraps() {
        let mut v = at(Item::SpectrumFps);
        let mut s = TuiSettings::default();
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
        assert_eq!(
            v.on_key(key(KeyCode::Enter), &mut s, d),
            Action::SettingsChanged
        );
        assert_eq!(s.spectrum_fps, 10, "Enter wraps");
        v.on_key(key(KeyCode::Left), &mut s, d);
        assert_eq!(s.spectrum_fps, 10);
    }

    #[test]
    fn cursor_skips_headings() {
        let mut v = Settings::default();
        let mut s = TuiSettings::default();
        let d = Daemon::Disconnected;
        assert_eq!(
            ITEMS[v.cursor],
            Item::LibraryPath,
            "starts past the heading"
        );
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(
            ITEMS[v.cursor],
            Item::LibraryPath,
            "the heading isn't selectable"
        );
        for _ in 0..4 {
            v.on_key(key(KeyCode::Down), &mut s, d);
        }
        assert_eq!(ITEMS[v.cursor], Item::Address);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::OutputDevice);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::Output);
        v.on_key(key(KeyCode::Down), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::SpectrumFps);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::Output);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::OutputDevice);
        v.on_key(key(KeyCode::Up), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::Address);
        v.on_key(key(KeyCode::Char('g')), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::LibraryPath);
        v.on_key(key(KeyCode::Char('G')), &mut s, d);
        assert_eq!(ITEMS[v.cursor], Item::Editor);

        assert!(!v.select(0), "heading");
        assert!(!v.select(8), "heading");
        assert!(!v.select(ITEMS.len()));
        assert!(v.select(3));
        assert_eq!(ITEMS[v.cursor], Item::AutoLyrics);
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
            })
        };
        let d = Daemon::Loaded(&on);
        assert_eq!(v.on_key(key(KeyCode::Right), &mut s, d), Action::Redraw);
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), patch(false));
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), patch(false));
        let off = daemon_settings(false);
        let d = Daemon::Loaded(&off);
        assert_eq!(v.on_key(key(KeyCode::Enter), &mut s, d), patch(true));
        assert_eq!(v.on_key(key(KeyCode::Left), &mut s, d), Action::Redraw);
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
        assert!(!v.select(3), "no mouse row change while editing");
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
