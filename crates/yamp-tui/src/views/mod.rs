//! Rendering. Views only read the [`App`]; all changes go through the app's handlers.

mod anim;
pub mod dependency;
pub mod download;
mod help;
pub mod input;
pub mod library;
pub mod list_pane;
pub mod logs;
pub mod meta_form;
pub mod now_playing;
pub mod queue;
pub mod quit;
pub mod settings;
pub mod song;
mod spectrum;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};

use yamp_proto::{Method, SongId};

use crate::app::{App, Modal, Pane, View};
use crate::mouse::Hit;
use crate::notice::Level;
use crate::route::Flow;
use crate::state::Conn;
use crate::views::now_playing::Button;
use crate::views::quit::{Answer, QuitPrompt};

/// What the app must do after a view handled a key.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Not a view key: try the global keymap.
    Ignored,
    Redraw,
    /// The view's data must be fetched again (filter or page changed).
    Fetch,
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
    /// The dependency modal's answer: `true` installs, `false` closes it.
    AnswerDependency(bool),
    /// Open a section (closes the modals).
    SwitchView(View),
    /// Close the top modal.
    CloseModal,
    OpenOutput,
    /// Ask for this output device (`None` = the system default) and close the popup.
    SetOutput(Option<String>),
    /// Flash a transport key and send its command.
    Press(Button, Method),
    /// Change the volume by this much.
    Volume(i16),
    /// Seek by this many ms.
    Seek(i64),
    /// Focus the next (`1`) / previous (`-1`) pane.
    CycleFocus(isize),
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
    let [nav, main, bar] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_nav(f, nav, app);
    app.main_area.set(main);
    if app.store.status.is_none() {
        f.render_widget(Paragraph::new("waiting for the daemon…").dim(), main);
    } else {
        match app.view {
            View::NowPlaying => now_playing::draw(f, main, app),
            View::Library => library::draw_view(f, main, app),
            View::Download => download::draw_view(f, main, app),
            View::Logs => app.logs.draw(f, main, &app.hits, app.focused(Pane::Logs)),
            View::Settings => app.settings_view.draw(
                f,
                main,
                (
                    &app.settings,
                    crate::app::settings_rows(&app.store.conn, app.daemon_settings.as_ref()),
                ),
                &app.store.audio,
                &app.hits,
                app.focused(Pane::Settings),
            ),
        }
        for (i, modal) in app.modals.iter().enumerate() {
            app.hits.set_layer(i + 1);
            match modal {
                Modal::Song => {
                    let inner = popup(f, main, " Song (Esc closes) ");
                    app.song.draw(f, inner, &app.hits);
                }
                Modal::Output => {
                    now_playing::draw_output_popup(f, main, app);
                }
            }
        }
    }
    draw_key_bar(f, bar, app);
    // A popup owns the keys: its own hints say them, so the global bar steps back.
    let popup_open = !app.modals.is_empty()
        || app.help
        || app.quit_prompt != QuitPrompt::Hidden
        || app.delete_prompt.is_some()
        || app.dependency.is_some();
    if popup_open {
        backdrop(f.buffer_mut(), bar);
    }
    if app.help {
        help::draw(f, main);
    }
    draw_quit(f, main, app.quit_prompt);
    draw_delete(f, main, app.delete_prompt.as_deref());
    if let Some(d) = &app.dependency {
        d.draw(f, main, app.search.provider_named(&d.provider));
    }
    // Last, so no backdrop dims it.
    if let Some(n) = &app.notice {
        draw_toast(f, main, n);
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

/// A bordered block with rounded corners: the one border style of the TUI.
pub fn block() -> Block<'static> {
    Block::bordered().border_type(BorderType::Rounded)
}

/// A pane's bordered block (F1): bold accent border and title when `focused`, dim when
/// not (popups take the focus, so no pane is focused under one).
pub fn pane_block<'a>(title: impl Into<Line<'a>>, focused: bool) -> Block<'a> {
    let b = block().title(title);
    if focused {
        let accent = Style::new().fg(Color::Cyan).bold();
        b.border_style(accent).title_style(accent)
    } else {
        b.border_style(Style::new().dim())
    }
}

/// A popup's key hints: each entry's keys black on cyan (like the key bar), then its
/// label in plain text, entries two cells apart. Bright, so they stand out from the
/// dimmed key bar while a popup is open.
pub fn hints(entries: &[(&str, &str)]) -> Line<'static> {
    let key_style = Style::new().fg(Color::Black).bg(Color::Cyan).bold();
    let mut spans = Vec::new();
    for (i, (keys, label)) in entries.iter().enumerate() {
        spans.push(Span::raw(if i == 0 { " " } else { "  " }));
        spans.push(Span::styled(keys.to_string(), key_style));
        spans.push(Span::raw(format!(" {label}")));
    }
    Line::from(spans)
}

/// Clears a box over `area` (2-cell margin left/right, 1 top/bottom), draws it as a
/// floating box (see [`floating`]) and returns the inside.
fn popup(f: &mut Frame, area: Rect, title: &str) -> Rect {
    floating(f, area, area.inner(Margin::new(2, 1)), title)
}

/// Draws a box over `r` that floats above the view (P1): the backdrop (see [`backdrop`])
/// from the top of the screen to the bottom of `main`, so the key bar below stays
/// readable, then the cleared box with an accent title. Returns the inside.
fn floating(f: &mut Frame, main: Rect, r: Rect, title: &str) -> Rect {
    let buf = f.buffer_mut();
    let under = Rect::new(buf.area.x, buf.area.y, buf.area.width, main.bottom());
    backdrop(buf, under);
    let block = block()
        .title(title.to_string())
        .title_style(Style::new().fg(Color::Cyan).bold());
    let inner = block.inner(r);
    f.render_widget(Clear, r);
    f.render_widget(block, r);
    inner
}

/// Dims every cell of `area` (clipped to the buffer) with fixed grey colours: the text
/// behind stays readable, and dimming twice (stacked popups) looks the same as once.
fn backdrop(buf: &mut Buffer, area: Rect) {
    let style = Style::new()
        .fg(Color::Indexed(242))
        .bg(Color::Indexed(234))
        .not_bold();
    buf.set_style(area.intersection(buf.area), style);
}

/// The nav pane (N1, N2): a box titled `yamp` (green connected, yellow connecting, red
/// disconnected, with the retry text on the right) holding the section buttons.
fn draw_nav(f: &mut Frame, area: Rect, app: &App) {
    let (color, state) = match &app.store.conn {
        Conn::Connected => (Color::Green, None),
        Conn::Connecting => (Color::Yellow, Some("connecting…".to_string())),
        Conn::Disconnected { retry_in, .. } => (
            Color::Red,
            Some(format!(
                "disconnected · retry in {}s",
                retry_in.as_secs_f32().ceil() as u64
            )),
        ),
    };
    let mut block = block().title(Line::from(Span::styled(
        " yamp ",
        Style::new().fg(color).bold(),
    )));
    if let Some(state) = state {
        block = block.title(
            Line::from(Span::styled(format!(" {state} "), Style::new().fg(color))).right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    let playing = app
        .store
        .status
        .as_ref()
        .is_some_and(|s| s.state == yamp_proto::PlaybackState::Playing);
    let mut spans = Vec::new();
    let mut x = inner.x;
    for (i, v) in View::ALL.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("│").dim());
            x = x.saturating_add(1);
        }
        let label = match v {
            View::NowPlaying if playing => format!(" {} ♪ ", v.title()),
            _ => format!(" {} ", v.title()),
        };
        let w = Span::raw(label.as_str()).width() as u16;
        app.hits.push(
            Rect::new(x, inner.y, w, 1).intersection(inner),
            Hit::Nav(*v),
        );
        x = x.saturating_add(w);
        let style = if *v == app.view {
            Style::new().bold().reversed()
        } else {
            Style::new()
        };
        spans.push(Span::styled(label, style));
    }
    f.render_widget(Paragraph::new(Line::from(spans)), inner);
}

/// A toast (T1): a box in the bottom-right corner of `area` (just above the key bar),
/// at most 60 cells or the area's width, the text word-wrapped; red for errors.
fn draw_toast(f: &mut Frame, area: Rect, notice: &crate::notice::Notice) {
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
        Level::Error => Style::new().fg(Color::Red).bold(),
    };
    let block = block()
        .border_style(style)
        .padding(ratatui::widgets::Padding::horizontal(1));
    f.render_widget(Clear, r);
    let text: Vec<Line> = lines.into_iter().map(|l| Line::styled(l, style)).collect();
    f.render_widget(Paragraph::new(text).block(block), r);
}

/// Greedy word wrap to lines of at most `width` cells (a longer word is cut).
fn wrap(text: &str, width: usize) -> Vec<String> {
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
fn draw_quit(f: &mut Frame, area: Rect, prompt: QuitPrompt) {
    let (question, hint) = match prompt {
        QuitPrompt::Hidden => return,
        QuitPrompt::Asking { owned: true } => (
            "Stop the daemon too? [Y/n]",
            hints(&[("y", "stop"), ("n", "keep"), ("Esc", "don't quit")]),
        ),
        QuitPrompt::Asking { owned: false } => (
            "Stop the daemon too? [y/N]",
            hints(&[("y", "stop"), ("n", "keep"), ("Esc", "don't quit")]),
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
    let inner = floating(f, area, r, " Quit ");
    let text = vec![
        Line::styled(question, Style::new().fg(Color::Yellow).bold()).centered(),
        hint.centered(),
    ];
    f.render_widget(Paragraph::new(text), inner);
}

fn draw_delete(f: &mut Frame, area: Rect, ids: Option<&[SongId]>) {
    let Some(ids) = ids else {
        return;
    };
    let question = format!("Delete {} song(s) and file(s)? [y/N]", ids.len());
    let hint = hints(&[("⏎/y", "delete"), ("Esc/n", "cancel")]);
    let width = (Span::raw(&question).width().max(hint.width()) as u16 + 6).min(area.width);
    let [r] = Layout::horizontal([Constraint::Length(width)])
        .flex(ratatui::layout::Flex::Center)
        .areas(area);
    let [r] = Layout::vertical([Constraint::Length(4)])
        .flex(ratatui::layout::Flex::Center)
        .areas(r);
    let inner = floating(f, area, r, " Delete ");
    let text = vec![
        Line::styled(question, Style::new().fg(Color::Yellow).bold()).centered(),
        hint.centered(),
    ];
    f.render_widget(Paragraph::new(text), inner);
}

/// The key bar (K1): the hinted keys of `App::hint_context`'s help section, then
/// `? help`, as many as fit. Keys are highlighted; a click on a key
/// presses it, on a label the entry's first key (`Hit::Key`).
fn draw_key_bar(f: &mut Frame, area: Rect, app: &App) {
    let key_style = Style::new().fg(Color::Black).bg(Color::Cyan);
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
            let inner = floating(f, main, Rect::new(4, 4, 8, 3), " x ");
            assert_eq!(inner, Rect::new(5, 5, 6, 1));
        })
        .unwrap();
        let buf = term.backend().buffer();
        let dimmed = |x, y| buf[(x, y)].bg == Color::Indexed(234);
        // Nav rows and main rows around the box are dimmed, the box isn't.
        assert!(dimmed(0, 0) && dimmed(19, 2) && dimmed(0, 6) && dimmed(19, 4));
        assert!(!dimmed(4, 4) && !dimmed(6, 5));
        // The key bar row stays as it is.
        assert!((0..20).all(|x| !dimmed(x, 7)));
    }
}
