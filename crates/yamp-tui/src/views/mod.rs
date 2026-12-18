//! Rendering. Views only read the [`App`]; all changes go through the app's handlers.

mod anim;
pub mod cassette;
pub mod download;
pub mod eq;
mod eq_response;
mod help;
pub mod input;
pub mod library;
pub mod list_pane;
pub mod logs;
pub mod meta_form;
pub mod now_playing;
pub mod one_time;
pub mod playlists;
pub mod queue;
pub mod quit;
pub mod rec_editor;
pub mod rec_meta;
pub mod recorder;
pub mod settings;
pub mod song;
mod spectrum;
pub mod waveform;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use yamp_proto::{Method, SongId};

use crate::app::{App, Modal, Pane, View};
use crate::mouse::Hit;
use crate::notice::Level;
use crate::route::Flow;
use crate::state::Conn;
use crate::theme::{Surface, Theme};
use crate::views::now_playing::Button;
use crate::views::quit::{Answer, QuitPrompt};

/// Which view's data an [`Action::Fetch`] refetches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchTarget {
    /// The Download section's remote search.
    Search,
    /// The library page.
    Library,
}

/// What the app must do after a view handled a key.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Not a view key: try the global keymap.
    Ignored,
    Redraw,
    /// The view's data must be fetched again (filter or page changed).
    Fetch(FetchTarget),
    /// Send a command (errors go to a toast).
    Command(Method),
    /// Show this song in the song view.
    Open(SongId),
    /// Edit the song view's lyrics in `$EDITOR`.
    EditLyrics,
    /// Edit the daemon's agent instruction in `$EDITOR`.
    EditAgentInstruction,
    /// Send `library.update_song`; the reply says whether the file was written.
    EditSong(Method),
    /// Send `library.fetch_lyrics` for this song; the reply goes to a toast.
    FetchLyrics(SongId),
    /// Send `library.mark_lyrics_synced` for this song; the reply goes to a toast.
    MarkLyricsSynced(SongId),
    /// Send `library.reset_plays` for this song; the reply goes to a toast.
    ResetPlays(SongId),
    /// Ask for confirmation before deleting these songs and their files.
    Delete(Vec<SongId>),
    /// Show a message in a toast.
    Notice(Level, String),
    /// A TUI setting changed: save the settings file.
    SettingsChanged,
    /// Send this `settings.set` patch to the daemon; the reply replaces the shown values.
    DaemonSetting(Method),
    // The app's own layers (spec 024: Root, overlays, Main).
    /// Quit at once, leaving the daemon (Ctrl-C while the quit prompt is shown).
    QuitNow,
    /// `q` / Ctrl-C: ask whether to stop the daemon (or stop / quit at once).
    RequestQuit,
    /// The quit prompt's answer.
    AnswerQuit(Answer),
    OpenHelp,
    CloseHelp,
    /// The delete confirm's answer: `true` deletes.
    ConfirmDelete(bool),
    /// Close the one-time notice and mark it seen.
    CloseNotice,
    /// Open a section (closes the modals).
    SwitchView(View),
    /// Close the top modal.
    CloseModal,
    OpenOutput,
    /// Ask for this output device (`None` = the system default) and close the popup.
    SetOutput(Option<String>),
    /// Flash a transport key and send its command.
    Press(Button, Method),
    /// Flash a pane toggle key, show / hide its Now playing pane and save the setting.
    TogglePane(now_playing::NowPane),
    /// Change the volume by this much.
    Volume(i16),
    /// Seek by this many ms.
    Seek(i64),
    /// Focus the next (`1`) / previous (`-1`) pane.
    CycleFocus(isize),
    /// An EQ view request (preview, save, tags for the prompt).
    Eq(eq::EqAction),
    /// A Recorder deck key.
    Rec(recorder::RecKey),
    /// Rename a recording session.
    RecRename {
        id: String,
        name: String,
    },
    /// Send this `playlists.*` request (the reply goes to a toast) and close the name
    /// modal.
    Playlist(Method),
    /// Open the name modal for this.
    PlaylistName(playlists::NameTarget),
    /// Ask before deleting a playlist.
    DeletePlaylist {
        id: yamp_proto::PlaylistId,
        name: String,
    },
    /// Ask before deleting a recording session and its files.
    RecDelete {
        id: String,
        name: String,
    },
    /// Open this recording session in the editor (after sending a pending edit).
    RecOpen(String),
    /// Close the editor (after sending a pending edit).
    RecClose,
    /// Ask whether to save this recording session to the library.
    RecSave(String),
    /// Send this `recorder.detect_gaps`; the reply is the editor's proposal.
    RecGaps(yamp_proto::Method),
}

impl Action {
    /// A layer that lets keys it ignores go on (spec 024 K3).
    pub fn or_pass(self) -> Flow<Action> {
        match self {
            Action::Ignored => Flow::Pass,
            a => Flow::Handled(a),
        }
    }

    /// A blocking layer: keys it ignores stop here.
    pub fn or_block(self) -> Flow<Action> {
        match self {
            Action::Ignored => Flow::Block,
            a => Flow::Handled(a),
        }
    }
}

pub fn draw(f: &mut Frame, app: &App) {
    app.hits.clear();
    // Filled: every cell starts on the `base` surface (classic paints nothing).
    let all = f.area();
    app.theme.fill(f.buffer_mut(), all, Surface::Base);
    let [nav, main, bar] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_nav(f, nav, app);
    app.main_area.set(main);
    if app.store.status.is_none() {
        f.render_widget(
            Paragraph::new("waiting for the daemon…").style(app.theme.palette.dim),
            main,
        );
    } else {
        // Every view but Now playing (which has the box) and the Recorder (its deck) starts
        // with the mini player (D6).
        let area = if matches!(app.view, View::NowPlaying | View::Recorder) {
            main
        } else {
            let [mini, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(main);
            now_playing::draw_mini(f, mini, app);
            rest
        };
        match app.view {
            View::NowPlaying => now_playing::draw(f, area, app),
            View::Library => library::draw_view(f, area, app),
            View::Playlists => playlists::draw_view(f, area, app),
            View::Download => download::draw_view(f, area, app),
            View::Recorder => recorder::draw_view(f, area, app),
            View::Eq => eq::draw_view(f, area, app),
            View::Logs => app
                .logs
                .draw(f, area, &app.hits, app.focused(Pane::Logs), &app.theme),
            View::Settings => app.settings_view.draw(
                f,
                area,
                (
                    &app.settings,
                    crate::app::settings_rows(&app.store.conn, app.daemon_settings.as_ref()),
                ),
                (&app.store.audio, &app.store.downloads),
                &app.hits,
                (app.focused(Pane::Settings), &app.theme),
            ),
        }
        for (i, modal) in app.modals.as_slice().iter().enumerate() {
            app.hits.set_layer(i + 1);
            match modal {
                Modal::Song => {
                    let inner = app.theme.popup(f, main, " Song (Esc closes) ");
                    app.song.draw(f, inner, &app.hits, &app.theme);
                }
                Modal::Output => {
                    now_playing::draw_output_popup(f, main, app);
                }
                Modal::Source => recorder::draw_source_popup(f, main, app),
                Modal::Name => playlists::draw_name_popup(f, main, app),
            }
        }
    }
    draw_key_bar(f, bar, app);
    // A popup owns the keys: its own hints say them, so the global bar steps back.
    if app.popup_open() || app.one_time.open().is_some() {
        app.theme.backdrop(f.buffer_mut(), bar);
    }
    if app.help {
        help::draw(f, main, app.view, &app.theme);
    }
    if let Some(n) = app.one_time.open() {
        one_time::draw(f, main, n, &app.theme);
    }
    draw_quit(f, main, app.quit.prompt(), &app.theme);
    draw_delete(f, main, app.delete_prompt.as_ref(), &app.theme);
    // Last, so no backdrop dims it.
    if let Some(n) = &app.notice {
        draw_toast(f, main, n, &app.theme);
    }
}

/// The longest prefix of `text` at most `width` cells wide.
pub fn fit(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = Span::raw(c.to_string()).width();
        if used + w > width {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

pub use crate::theme::block;

/// The nav pane (N1, N2): a box titled `yamp` (green connected, yellow connecting, red
/// disconnected, with the retry text on the right) holding the section buttons.
fn draw_nav(f: &mut Frame, area: Rect, app: &App) {
    let p = app.theme.palette;
    let (style, state) = match &app.store.conn {
        Conn::Connected => (p.success, None),
        Conn::Connecting => (p.warning, Some("connecting…".to_string())),
        Conn::Disconnected { retry_in, .. } => (
            p.error,
            Some(format!(
                "disconnected · retry in {}s",
                retry_in.as_secs_f32().ceil() as u64
            )),
        ),
    };
    let title = Line::from(Span::styled(" yamp ", style.bold()));
    let mut right = Vec::new();
    // A recorder save runs in the background: say so on every view.
    if let Some(note) = app.recorder.save_note() {
        right.push(Line::from(Span::styled(
            format!(" {note} "),
            p.warning.bold(),
        )));
    }
    if let Some(state) = state {
        right.push(Line::from(Span::styled(format!(" {state} "), style)));
    }
    let inner = app.theme.nav_frame(f, area, &title, &right);
    let playing = app
        .store
        .status
        .as_ref()
        .is_some_and(|s| s.state == yamp_proto::PlaybackState::Playing);
    let label = |v: &View, pad: &str| match v {
        View::NowPlaying if playing => format!("{pad}{} ♪{pad}", v.title()),
        _ => format!("{pad}{}{pad}", v.title()),
    };
    // The labels lose their padding when they don't fit with it.
    let full: usize = View::ALL
        .iter()
        .map(|v| Span::raw(label(v, " ")).width() + 1)
        .sum();
    let pad = if full.saturating_sub(1) <= usize::from(inner.width) {
        " "
    } else {
        ""
    };
    let mut spans = Vec::new();
    let mut x = inner.x;
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            spans.push(app.theme.nav_sep());
            x = x.saturating_add(1);
        }
        let label = label(v, pad);
        let w = Span::raw(label.as_str()).width() as u16;
        app.hits.push(
            Rect::new(x, inner.y, w, 1).intersection(inner),
            Hit::Nav(*v),
        );
        x = x.saturating_add(w);
        spans.push(Span::styled(label, app.theme.nav_chip(*v == app.view)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
    let used = x.saturating_sub(inner.x);
    app.theme
        .nav_titles(f.buffer_mut(), inner, used, &title, &right);
}

/// A toast (T1): a box in the bottom-right corner of `area` (just above the key bar),
/// at most 60 cells or the area's width, the text word-wrapped; red for errors.
fn draw_toast(f: &mut Frame, area: Rect, notice: &crate::notice::Notice, theme: &Theme) {
    let max_inner = area.width.min(60).saturating_sub(4) as usize;
    if max_inner == 0 || area.height < 3 {
        return;
    }
    let lines = wrap(&notice.text, max_inner);
    let inner_w = lines
        .iter()
        .map(|l| Span::raw(l.as_str()).width())
        .max()
        .unwrap_or(0);
    let height = (lines.len() as u16 + 2).min(area.height);
    let width = inner_w as u16 + 4;
    let r = Rect::new(area.right() - width, area.bottom() - height, width, height);
    let style = match notice.level {
        Level::Info => Style::new(),
        Level::Error => theme.palette.error.bold(),
    };
    let inner = theme.toast(f, r, style);
    let text: Vec<Line> = lines.into_iter().map(|l| Line::styled(l, style)).collect();
    f.render_widget(Paragraph::new(text), inner);
}

/// Greedy word wrap to lines of at most `width` cells (a longer word is cut).
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let used = Span::raw(line.as_str()).width();
            let sep = usize::from(!line.is_empty());
            let w = Span::raw(word.as_str()).width();
            if used + sep + w <= width {
                if sep == 1 {
                    line.push(' ');
                }
                line.push_str(&word);
                break;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                continue;
            }
            // The word alone is too long: cut it.
            let cut: String = word.chars().take(width).collect();
            word = word.chars().skip(width).collect();
            lines.push(cut);
            if word.is_empty() {
                break;
            }
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// The quit dialog (T3), centred in `area`.
fn draw_quit(f: &mut Frame, area: Rect, prompt: QuitPrompt, theme: &Theme) {
    let (question, hint) = match prompt {
        QuitPrompt::Hidden => return,
        QuitPrompt::Asking => (
            "Stop the daemon too? [y/N]",
            theme.hints(&[("y", "stop"), ("n", "keep"), ("Esc", "don't quit")]),
        ),
        QuitPrompt::Stopping => ("stopping the daemon…", Line::raw("")),
    };
    let width = (Span::raw(question).width().max(hint.width()) as u16 + 6).min(area.width);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(4)])
        .flex(ratatui::layout::Flex::Center)
        .areas(r);
    let inner = theme.floating(f, area, r, " Quit ");
    let text = vec![
        Line::styled(question, theme.palette.highlight.bold()).centered(),
        hint.centered(),
    ];
    f.render_widget(Paragraph::new(text), inner);
}

fn draw_delete(
    f: &mut Frame,
    area: Rect,
    prompt: Option<&crate::app::DeletePrompt>,
    theme: &Theme,
) {
    use crate::app::DeletePrompt;
    let Some(prompt) = prompt else {
        return;
    };
    let question = match prompt {
        DeletePrompt::Songs(ids) => format!("Move {} song(s) to trash? [y/N]", ids.len()),
        DeletePrompt::EqProfile(_, name) => format!("Delete the EQ profile {name}? [y/N]"),
        DeletePrompt::Playlist(_, name) => format!("Delete playlist \"{name}\"? [y/N]"),
        DeletePrompt::RecSession(_, name) => {
            format!("Delete the recording \"{name}\" and its files? [y/N]")
        }
        DeletePrompt::RecSave(_, name, n) => {
            format!("Save {n} segment(s) of \"{name}\" to the library? [y/N]")
        }
        DeletePrompt::RecRaw(_, name) => {
            format!("Saved. Delete the raw recording \"{name}\"? The songs stay. [y/N]")
        }
    };
    let (title, verb) = match prompt {
        DeletePrompt::RecSave(..) => (" Save ", "save"),
        _ => (" Delete ", "delete"),
    };
    let hint = theme.hints(&[("⏎/y", verb), ("Esc/n", "cancel")]);
    let width = (Span::raw(&question).width().max(hint.width()) as u16 + 6).min(area.width);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(4)])
        .flex(ratatui::layout::Flex::Center)
        .areas(r);
    let inner = theme.floating(f, area, r, title);
    let text = vec![
        Line::styled(question, theme.palette.highlight.bold()).centered(),
        hint.centered(),
    ];
    f.render_widget(Paragraph::new(text), inner);
}

/// The key bar (K1): the hinted keys of `App::hint_context`'s help section, then
/// `? help`, as many as fit. Keys are highlighted; a click on a key
/// presses it, on a label the entry's first key (`Hit::Key`).
fn draw_key_bar(f: &mut Frame, area: Rect, app: &App) {
    let key_style = app.theme.accent_fill();
    let room = (area.width as usize).saturating_sub(2);
    let entries = help::fit(help::bar_entries(app.hint_context()), room);
    let mut spans = vec![Span::raw(" ")];
    let mut x = area.x + 1;
    for (i, (keys, label)) in entries.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
            x += 2;
        }
        let first = keys.iter().find_map(|k| help::parse_key(k));
        for (j, k) in keys.iter().enumerate() {
            if j > 0 {
                spans.push(Span::styled(" ", key_style));
                x += 1;
            }
            let w = Span::raw(*k).width() as u16;
            if let Some(ev) = help::parse_key(k) {
                app.hits.push(Rect::new(x, area.y, w, 1), Hit::Key(ev));
            }
            spans.push(Span::styled(*k, key_style));
            x += w;
        }
        let label = format!(" {label}");
        let w = Span::raw(label.as_str()).width() as u16;
        if let Some(ev) = first {
            app.hits.push(Rect::new(x, area.y, w, 1), Hit::Key(ev));
        }
        spans.push(Span::raw(label));
        x += w;
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// `m:ss` (or `h:mm:ss`).
pub fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How long ago `then` was, at `now` (unix seconds): `now`, `5m`, `3h`, `12d`.
pub fn fmt_ago(then: i64, now: i64) -> String {
    let s = (now - then).max(0);
    match s {
        ..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ages() {
        let now = 1_000_000;
        assert_eq!(fmt_ago(now + 5, now), "now", "clock skew");
        assert_eq!(fmt_ago(now - 59, now), "now");
        assert_eq!(fmt_ago(now - 300, now), "5m");
        assert_eq!(fmt_ago(now - 3 * 3600 - 59, now), "3h");
        assert_eq!(fmt_ago(now - 12 * 86_400, now), "12d");
    }

    #[test]
    fn wraps_words_and_cuts_long_ones() {
        assert_eq!(wrap("a bb ccc", 4), ["a bb", "ccc"]);
        assert_eq!(wrap("abcdefghij x", 4), ["abcd", "efgh", "ij x"]);
        assert_eq!(wrap("", 4), [""]);
    }

    #[test]
    fn formats_durations() {
        assert_eq!(fmt_ms(0), "0:00");
        assert_eq!(fmt_ms(65_999), "1:05");
        assert_eq!(fmt_ms(3_725_000), "1:02:05");
    }

    #[test]
    fn floating_dims_everything_above_the_key_bar() {
        let backend = ratatui::backend::TestBackend::new(20, 8);
        let mut term = ratatui::Terminal::new(backend).unwrap();
        term.draw(|f| {
            let main = Rect::new(0, 3, 20, 4);
            let inner = Theme::default().floating(f, main, Rect::new(4, 4, 8, 3), " x ");
            assert_eq!(inner, Rect::new(5, 5, 6, 1));
        })
        .unwrap();
        let buf = term.backend().buffer();
        let dimmed = |x, y| buf[(x, y)].bg == ratatui::style::Color::Indexed(234);
        // Nav rows and main rows around the box are dimmed, the box isn't.
        assert!(dimmed(0, 0) && dimmed(19, 2) && dimmed(0, 6) && dimmed(19, 4));
        assert!(!dimmed(4, 4) && !dimmed(6, 5));
        // The key bar row stays as it is.
        assert!((0..20).all(|x| !dimmed(x, 7)));
    }

    /// Spec 049 D4: views take every colour and fading modifier from the theme's roles,
    /// so a palette change reaches them. Scans the non-test code of every view.
    #[test]
    fn views_use_no_hard_coded_colours() {
        const COLOURS: [&str; 16] = [
            "black",
            "red",
            "green",
            "yellow",
            "blue",
            "magenta",
            "cyan",
            "gray",
            "dark_gray",
            "light_red",
            "light_green",
            "light_yellow",
            "light_blue",
            "light_magenta",
            "light_cyan",
            "white",
        ];
        let mut banned: Vec<String> = ["Color::", ".dim()", ".reversed()", "Modifier::DIM"]
            .into_iter()
            .chain(["Modifier::REVERSED"])
            .map(String::from)
            .collect();
        for c in COLOURS {
            banned.push(format!(".{c}()"));
            banned.push(format!(".on_{c}()"));
        }
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/views");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            // The test module comes last in every view (indented `#[cfg(test)]` items stay in).
            let code = text.split("\n#[cfg(test)]\n").next().unwrap_or("");
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            for (i, line) in code.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                if banned.iter().any(|b| line.contains(b.as_str())) {
                    found.push(format!("{name}:{}: {}", i + 1, line.trim()));
                }
            }
        }
        assert!(
            found.is_empty(),
            "use theme roles instead:\n{}",
            found.join("\n")
        );
    }
}
