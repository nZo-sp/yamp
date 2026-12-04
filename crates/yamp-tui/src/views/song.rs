//! Song detail: metadata, play stats (reset with a confirm), tags (add/remove inline) and
//! lyrics (edited in `$EDITOR`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use yamp_proto::{EnqueuePosition, LyricsFormat, LyricsSource, Method, SongDetail, SongId};

use super::input::{Prompt, PromptKey};
use super::meta_form::{FormKey, MetaForm};
use super::{Action, fmt_ago, fmt_ms, now_secs};
use crate::mouse::{Hit, Hits, ListId};
use crate::notice::Level;
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, SongLayer, lookup};

/// Edited lyrics waiting for the plain/lrc choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingLyrics {
    pub id: SongId,
    pub text: String,
    /// Preselected format (`Enter`).
    pub guess: LyricsFormat,
}

#[derive(Debug, Default)]
pub struct SongView {
    /// The song shown; `None` until one is opened.
    pub id: Option<SongId>,
    pub detail: Option<SongDetail>,
    pub selected_tag: usize,
    pub scroll: u16,
    pub prompt: Option<Prompt>,
    pub pending: Option<PendingLyrics>,
    /// The metadata form (`E`), drawn over the tags and lyrics.
    pub form: Option<MetaForm>,
    /// `X` asked "Reset play stats? [y/N]".
    pub confirm_reset: bool,
    pub generation: u64,
    pub loading: bool,
    /// What `detail` was fetched for (library revision, connect count); `None` forces a
    /// fetch.
    pub loaded_for: Option<(u64, u64)>,
}

impl SongView {
    pub fn open(&mut self, id: SongId) {
        if self.id != Some(id) {
            *self = Self {
                id: Some(id),
                generation: self.generation,
                ..Self::default()
            };
        }
        self.loaded_for = None;
    }

    pub fn set_detail(&mut self, detail: SongDetail) {
        self.selected_tag = self
            .selected_tag
            .min(detail.song.tags.len().saturating_sub(1));
        self.detail = Some(detail);
    }

    /// The open sub-layer that takes the keys, in [`Self::on_key`]'s order.
    pub fn layer(&self) -> Option<SongLayer> {
        if self.confirm_reset {
            Some(SongLayer::ResetConfirm)
        } else if self.pending.is_some() {
            Some(SongLayer::LyricsFormat)
        } else if self.form.is_some() {
            Some(SongLayer::Form)
        } else if self.prompt.is_some() {
            Some(SongLayer::Prompt)
        } else {
            None
        }
    }

    /// The lyrics to put in the editor, and the file extension to use.
    pub fn lyrics_for_editing(&self) -> Option<(SongId, String, &'static str)> {
        let d = self.detail.as_ref()?;
        Some(match &d.lyrics {
            Some(l) if l.format == LyricsFormat::Lrc => (d.song.id, l.text.clone(), "lrc"),
            Some(l) => (d.song.id, l.text.clone(), "txt"),
            None => (d.song.id, String::new(), "txt"),
        })
    }

    /// Called with the editor's result. Returns the command to send at once (no change, or
    /// blank text = delete), or `None` when the format must be chosen first.
    pub fn edited(&mut self, id: SongId, text: String) -> Option<Option<Method>> {
        let before = self
            .detail
            .as_ref()
            .and_then(|d| d.lyrics.as_ref())
            .map(|l| l.text.as_str());
        if before.unwrap_or("").trim_end() == text.trim_end() {
            return Some(None);
        }
        if text.trim().is_empty() {
            return Some(Some(Method::SetLyrics {
                id,
                text: String::new(),
                format: LyricsFormat::Plain,
            }));
        }
        let guess = if looks_like_lrc(&text) {
            LyricsFormat::Lrc
        } else {
            LyricsFormat::Plain
        };
        self.pending = Some(PendingLyrics { id, text, guess });
        None
    }

    /// A key for the open sub-layer ([`Self::layer`]), else for the modal itself.
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        match self.layer() {
            Some(SongLayer::ResetConfirm) => self.reset_key(key),
            Some(SongLayer::LyricsFormat) => self.format_key(key),
            Some(SongLayer::Form) => self.form_key(key),
            Some(SongLayer::Prompt) => self.prompt_key(key),
            None => self.modal_key(key),
        }
    }

    /// "Reset play stats? [y/N]" ([`RESET_KEYS`]): only `y` resets; any other key cancels.
    fn reset_key(&mut self, key: KeyEvent) -> Action {
        self.confirm_reset = false;
        match (lookup(&[RESET_KEYS], key, Phase::Bubble), &self.detail) {
            (Some(ResetKey::Yes), Some(d)) => Action::ResetPlays(d.song.id),
            _ => Action::Redraw,
        }
    }

    /// The lyrics format choice ([`LYRICS_FORMAT_KEYS`]); other keys keep it open.
    fn format_key(&mut self, key: KeyEvent) -> Action {
        let Some(p) = &self.pending else {
            return Action::Ignored;
        };
        let format = match lookup(&[LYRICS_FORMAT_KEYS], key, Phase::Bubble) {
            Some(FormatKey::Plain) => LyricsFormat::Plain,
            Some(FormatKey::Lrc) => LyricsFormat::Lrc,
            Some(FormatKey::Guess) => p.guess,
            Some(FormatKey::Discard) => {
                self.pending = None;
                return Action::Redraw;
            }
            None => return Action::Redraw,
        };
        let p = self.pending.take().expect("checked above");
        Action::Command(Method::SetLyrics {
            id: p.id,
            text: p.text,
            format,
        })
    }

    fn form_key(&mut self, key: KeyEvent) -> Action {
        let Some(form) = &mut self.form else {
            return Action::Ignored;
        };
        match form.on_key(key) {
            FormKey::Editing => Action::Redraw,
            FormKey::Cancel => {
                self.form = None;
                Action::Redraw
            }
            // Stay in the form so the user can fix it.
            FormKey::Submit(Err(e)) => Action::Notice(Level::Error, e),
            FormKey::Submit(Ok(method)) => {
                self.form = None;
                match method {
                    Some(m) => Action::EditSong(m),
                    None => Action::Notice(Level::Info, "no changes".into()),
                }
            }
        }
    }

    fn prompt_key(&mut self, key: KeyEvent) -> Action {
        let Some(prompt) = &mut self.prompt else {
            return Action::Ignored;
        };
        match prompt.on_key(key) {
            PromptKey::Editing => Action::Redraw,
            PromptKey::Cancel => {
                self.prompt = None;
                Action::Redraw
            }
            PromptKey::Submit => {
                let text = self.prompt.take().expect("checked above").text;
                match (self.id, text.trim()) {
                    (Some(id), tag) if !tag.is_empty() => Action::Command(Method::AddTag {
                        id,
                        tag: tag.to_string(),
                    }),
                    _ => Action::Redraw,
                }
            }
        }
    }

    /// The modal's own keys ([`SONG_KEYS`]); `Esc` closes it, the rest need the details.
    fn modal_key(&mut self, key: KeyEvent) -> Action {
        let Some(k) = lookup(&[SONG_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        if k == SongKey::Close {
            return Action::CloseModal;
        }
        let Some(detail) = &self.detail else {
            return Action::Ignored;
        };
        let id = detail.song.id;
        let tags = &detail.song.tags;
        match k {
            SongKey::TagDown if self.selected_tag + 1 < tags.len() => {
                self.selected_tag += 1;
            }
            SongKey::TagDown => return Action::Ignored,
            SongKey::TagUp => {
                self.selected_tag = self.selected_tag.saturating_sub(1);
            }
            SongKey::ScrollDown => self.scroll = self.scroll.saturating_add(5),
            SongKey::ScrollUp => self.scroll = self.scroll.saturating_sub(5),
            SongKey::AddTag => self.prompt = Some(Prompt::new("add tag", "")),
            SongKey::RemoveTag => {
                return tags.get(self.selected_tag).map_or(Action::Ignored, |tag| {
                    Action::Command(Method::RemoveTag {
                        id,
                        tag: tag.clone(),
                    })
                });
            }
            SongKey::EditLyrics => return Action::EditLyrics,
            SongKey::FetchLyrics => return Action::FetchLyrics(id),
            SongKey::MarkSynced => {
                return match &detail.lyrics {
                    Some(l) if l.needs_sync => Action::MarkLyricsSynced(id),
                    Some(_) => Action::Notice(Level::Info, "lyrics are already synced".into()),
                    None => Action::Notice(Level::Info, "no lyrics".into()),
                };
            }
            SongKey::Edit => self.form = Some(MetaForm::new(&detail.song)),
            SongKey::ResetPlays => self.confirm_reset = true,
            SongKey::Delete => return Action::Delete(vec![id]),
            SongKey::Play => {
                return Action::Command(Method::QueueAdd {
                    songs: Some(vec![id]),
                    tags: None,
                    position: EnqueuePosition::Now,
                });
            }
            SongKey::Close => unreachable!("handled above"),
        }
        Action::Redraw
    }

    /// Moves the tag cursor to tag `i` (mouse); false if there is no such tag.
    pub fn select_tag(&mut self, i: usize) -> bool {
        let ok = self.detail.as_ref().is_some_and(|d| i < d.song.tags.len());
        if ok {
            self.selected_tag = i;
        }
        ok
    }

    /// Scrolls the lyrics by `rows` (negative = up), like `J`/`K`.
    pub fn scroll_lyrics(&mut self, rows: i16) {
        self.scroll = self.scroll.saturating_add_signed(rows);
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits) {
        let Some(d) = &self.detail else {
            let msg = if self.loading {
                " loading…"
            } else {
                " no details"
            };
            f.render_widget(Paragraph::new(msg).dim(), area);
            return;
        };
        let [head, body, footer] = Layout::vertical([
            Constraint::Length(4),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(area);
        let s = &d.song;
        let mut info = vec![
            s.artist.clone(),
            s.album.clone(),
            s.year.map(|y| y.to_string()),
            s.genre.clone(),
            s.duration_ms.map(fmt_ms),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        if info.is_empty() {
            info = "unknown artist".into();
        }
        let mut title = vec![Span::raw(format!(" {}", s.title)).bold()];
        if s.missing {
            title.push(Span::styled("  (missing)", Style::new().fg(Color::Red)));
        }
        let head_lines = vec![
            Line::from(title),
            Line::from(format!(" {info}")),
            Line::from(format!(" {}", s.path)).dim(),
            Line::from(format!(" {}", stats_line(s, now_secs()))).dim(),
        ];
        f.render_widget(Paragraph::new(head_lines), head);

        if let Some(form) = &self.form {
            form.draw(f, body);
            f.render_widget(
                super::hints(&[("Tab ↑↓", "field"), ("⏎", "save"), ("Esc", "cancel")])
                    .spans
                    .into_iter()
                    .chain([Span::raw("  empty clears").dim()])
                    .collect::<Line>(),
                footer,
            );
            return;
        }
        let [tags_area, lyrics_area] =
            Layout::horizontal([Constraint::Length(28), Constraint::Min(0)]).areas(body);
        let tag_block = super::block().title(format!(" Tags ({}) ", s.tags.len()));
        if s.tags.is_empty() {
            f.render_widget(
                Paragraph::new(" none: t adds one").dim().block(tag_block),
                tags_area,
            );
        } else {
            let items = s.tags.iter().map(|t| ListItem::new(format!(" {t}")));
            let list = List::new(items)
                .block(tag_block)
                .style(Style::new().fg(Color::Cyan))
                .highlight_style(Style::new().reversed());
            let mut state = ListState::default().with_selected(Some(self.selected_tag));
            f.render_stateful_widget(list, tags_area, &mut state);
            let first = state.offset();
            let list = ListId::SongTags;
            hits.push(super::block().inner(tags_area), Hit::List { list, first });
        }

        let (lyrics_title, text) = match &d.lyrics {
            Some(l) => {
                let fmt = match l.format {
                    LyricsFormat::Plain => "plain",
                    LyricsFormat::Lrc => "lrc",
                };
                let source = match l.source {
                    LyricsSource::User => "yours",
                    LyricsSource::Lrclib => "lrclib",
                };
                let sync = if l.needs_sync { " · needs sync" } else { "" };
                (
                    format!(" Lyrics ({fmt} · {source}{sync}) "),
                    l.text.as_str(),
                )
            }
            None => (" Lyrics ".to_string(), ""),
        };
        let lyrics = if text.is_empty() {
            Paragraph::new(" none: e opens $EDITOR · F fetches from lrclib").dim()
        } else {
            Paragraph::new(text)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0))
        };
        f.render_widget(
            lyrics.block(super::block().title(lyrics_title)),
            lyrics_area,
        );
        let list = ListId::SongLyrics;
        hits.push(
            super::block().inner(lyrics_area),
            Hit::List { list, first: 0 },
        );

        if self.confirm_reset {
            let mut line = Line::from(" Reset play stats?  ").bold();
            line.extend(super::hints(&[("y", "reset"), ("n/Esc", "keep")]).spans);
            f.render_widget(line, footer);
        } else if let Some(p) = &self.pending {
            let guess = match p.guess {
                LyricsFormat::Plain => "plain",
                LyricsFormat::Lrc => "lrc",
            };
            let mut line = Line::from(" Save lyrics as: ").bold();
            line.extend(
                super::hints(&[
                    ("p", "plain"),
                    ("l", "lrc"),
                    ("⏎", guess),
                    ("Esc", "discard"),
                ])
                .spans,
            );
            f.render_widget(line, footer);
        } else if let Some(p) = &self.prompt {
            p.draw(f, footer);
        } else {
            let mut entries = vec![
                ("⏎", "play now"),
                ("t", "add tag"),
                ("d", "remove tag"),
                ("↑↓", "select tag"),
                ("e", "edit lyrics"),
                ("F", "fetch lyrics"),
            ];
            if d.lyrics.as_ref().is_some_and(|l| l.needs_sync) {
                entries.push(("S", "mark synced"));
            }
            entries.extend([
                ("E", "edit metadata"),
                ("X", "reset plays"),
                ("J/K", "scroll lyrics"),
                ("Esc", "close"),
            ]);
            f.render_widget(super::hints(&entries), footer);
        }
    }
}

/// `plays: 12 · last: 3h ago`, or `plays: 0` when never played.
fn stats_line(s: &yamp_proto::Song, now: i64) -> String {
    match s.last_played {
        Some(t) if s.play_count > 0 => {
            let ago = match fmt_ago(t, now) {
                a if a == "now" => "just now".to_string(),
                a => format!("{a} ago"),
            };
            format!("plays: {} · last: {ago}", s.play_count)
        }
        _ => format!("plays: {}", s.play_count),
    }
}

/// True if any line starts with an LRC time tag like `[01:23.45]`.
fn looks_like_lrc(text: &str) -> bool {
    text.lines().any(|l| {
        let Some(rest) = l.trim_start().strip_prefix('[') else {
            return false;
        };
        let Some((mm, rest)) = rest.split_once(':') else {
            return false;
        };
        !mm.is_empty()
            && mm.chars().all(|c| c.is_ascii_digit())
            && rest.starts_with(|c: char| c.is_ascii_digit())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongKey {
    Play,
    TagUp,
    TagDown,
    AddTag,
    RemoveTag,
    EditLyrics,
    FetchLyrics,
    MarkSynced,
    ResetPlays,
    Delete,
    Edit,
    ScrollUp,
    ScrollDown,
    Close,
}

/// The reset confirm's key (spec 024 `Song(ResetConfirm)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKey {
    Yes,
}

/// The reset confirm's table (no help section: the footer says it).
pub const RESET_KEYS: &[Binding<ResetKey>] = &[Binding {
    pats: &[(KeyPat::any(KeyCode::Char('y')), ResetKey::Yes)],
    keys: "y",
    help: "reset play stats (any other key cancels)",
    bar: None,
}];

/// The lyrics format choice's keys (spec 024 `Song(LyricsFormat)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatKey {
    Plain,
    Lrc,
    /// Enter: the guessed format.
    Guess,
    Discard,
}

/// The lyrics format choice's table (no help section: the footer says it).
pub const LYRICS_FORMAT_KEYS: &[Binding<FormatKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('p')), FormatKey::Plain)],
        keys: "p",
        help: "save as plain lyrics",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('l')), FormatKey::Lrc)],
        keys: "l",
        help: "save as timed (lrc) lyrics",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), FormatKey::Guess)],
        keys: "⏎",
        help: "save in the guessed format",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), FormatKey::Discard)],
        keys: "Esc",
        help: "discard the edit",
        bar: None,
    },
];

/// The song modal's table (help section `Song`).
pub const SONG_KEYS: &[Binding<SongKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), SongKey::Play)],
        keys: "⏎",
        help: "play now",
        bar: Some("play"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Up), SongKey::TagUp),
            (KeyPat::any(KeyCode::Down), SongKey::TagDown),
        ],
        keys: "↑↓",
        help: "select tag",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('t')), SongKey::AddTag),
            (KeyPat::any(KeyCode::Char('d')), SongKey::RemoveTag),
            (KeyPat::any(KeyCode::Delete), SongKey::RemoveTag),
        ],
        keys: "t  d",
        help: "add / remove tag",
        bar: Some("tag +/-"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('e')), SongKey::EditLyrics)],
        keys: "e",
        help: "edit lyrics in $EDITOR",
        bar: Some("lyrics"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('F')), SongKey::FetchLyrics)],
        keys: "F",
        help: "fetch lyrics (lrclib.net)",
        bar: Some("fetch"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('S')), SongKey::MarkSynced)],
        keys: "S",
        help: "mark lyrics as synced",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('X')), SongKey::ResetPlays)],
        keys: "X",
        help: "reset play stats (asks first)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('D')), SongKey::Delete)],
        keys: "D",
        help: "delete song and file (asks first)",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('E')), SongKey::Edit)],
        keys: "E",
        help: "edit title / artist / album / year / genre",
        bar: Some("edit"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Char('J')), SongKey::ScrollDown),
            (KeyPat::any(KeyCode::Char('K')), SongKey::ScrollUp),
            (KeyPat::any(KeyCode::PageUp), SongKey::ScrollUp),
            (KeyPat::any(KeyCode::PageDown), SongKey::ScrollDown),
        ],
        keys: "J K  PgUp PgDn",
        help: "scroll lyrics",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), SongKey::Close)],
        keys: "Esc",
        help: "close",
        bar: Some("close"),
    },
];

/// The song modal (spec 024 `Modal(Song)`): `Esc` closes it. While a sub-layer is open
/// [`SongSub`] has the keys.
impl KeyLayer for SongView {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.layer().is_some() {
            return Flow::Pass;
        }
        self.modal_key(key).or_pass()
    }

    fn child(&self) -> Option<LayerId> {
        self.layer().map(LayerId::Song)
    }
}

/// The song modal's open sub-layer (spec 024 `Song(_)`: form, tag prompt, lyrics format,
/// reset confirm): it takes every key; `Esc` closes it, not the modal.
pub struct SongSub<'a>(pub &'a mut SongView);

impl KeyLayer for SongSub<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.on_key(key).or_block()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use yamp_proto::{Lyrics, Song};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn view(tags: &[&str], lyrics: Option<&str>) -> SongView {
        let mut v = SongView::default();
        v.open(7);
        v.set_detail(SongDetail {
            song: Song {
                id: 7,
                path: "a.mp3".into(),
                title: "a".into(),
                artist: None,
                album: None,
                duration_ms: None,
                year: None,
                genre: None,
                missing: false,
                play_count: 0,
                last_played: None,
                tags: tags.iter().map(|t| t.to_string()).collect(),
            },
            lyrics: lyrics.map(|t| Lyrics {
                text: t.into(),
                format: LyricsFormat::Plain,
                source: Default::default(),
                needs_sync: false,
            }),
        });
        v
    }

    #[test]
    fn stats_line_and_reset_confirm() {
        let mut v = view(&[], None);
        let now = 1_000_000;
        let song = &v.detail.as_ref().unwrap().song;
        assert_eq!(stats_line(song, now), "plays: 0");
        let played = Song {
            play_count: 12,
            last_played: Some(now - 3 * 3600),
            ..song.clone()
        };
        assert_eq!(stats_line(&played, now), "plays: 12 · last: 3h ago");
        let just = Song {
            last_played: Some(now),
            ..played
        };
        assert_eq!(stats_line(&just, now), "plays: 12 · last: just now");

        // Anything but `y` cancels, and the key is swallowed.
        assert_eq!(v.on_key(key(KeyCode::Char('X'))), Action::Redraw);
        assert!(v.layer().is_some());
        assert_eq!(v.on_key(key(KeyCode::Enter)), Action::Redraw);
        assert!(!v.layer().is_some());
        v.on_key(key(KeyCode::Char('X')));
        assert_eq!(v.on_key(key(KeyCode::Char('Y'))), Action::Redraw);
        v.on_key(key(KeyCode::Char('X')));
        assert_eq!(v.on_key(key(KeyCode::Char('y'))), Action::ResetPlays(7));
        assert!(!v.confirm_reset);
    }

    #[test]
    fn detects_lrc() {
        assert!(looks_like_lrc("[ar: x]\n[00:12.34] hello"));
        assert!(!looks_like_lrc("[Chorus]\nla la"));
        assert!(!looks_like_lrc("plain words"));
    }

    #[test]
    fn add_and_remove_tags() {
        let mut v = view(&["live", "rock"], None);
        v.on_key(key(KeyCode::Char('t')));
        for c in " Jazz ".chars() {
            v.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            v.on_key(key(KeyCode::Enter)),
            Action::Command(Method::AddTag {
                id: 7,
                tag: "Jazz".into()
            })
        );
        v.on_key(key(KeyCode::Down));
        assert_eq!(
            v.on_key(key(KeyCode::Char('d'))),
            Action::Command(Method::RemoveTag {
                id: 7,
                tag: "rock".into()
            })
        );
        assert_eq!(v.on_key(key(KeyCode::Char('F'))), Action::FetchLyrics(7));
        assert_eq!(v.on_key(key(KeyCode::Char('D'))), Action::Delete(vec![7]));
    }

    #[test]
    fn mark_synced_key() {
        let mut v = view(&[], None);
        assert!(matches!(
            v.on_key(key(KeyCode::Char('S'))),
            Action::Notice(Level::Info, _)
        ));
        let mut v = view(&[], Some("[00:01]x"));
        assert!(matches!(
            v.on_key(key(KeyCode::Char('S'))),
            Action::Notice(Level::Info, _)
        ));
        v.detail
            .as_mut()
            .unwrap()
            .lyrics
            .as_mut()
            .unwrap()
            .needs_sync = true;
        assert_eq!(
            v.on_key(key(KeyCode::Char('S'))),
            Action::MarkLyricsSynced(7)
        );
    }

    #[test]
    fn edited_lyrics_flow() {
        let mut v = view(&[], Some("old"));
        assert_eq!(v.on_key(key(KeyCode::Char('e'))), Action::EditLyrics);
        // Unchanged (modulo trailing newline): nothing to send.
        assert_eq!(v.edited(7, "old\n".into()), Some(None));
        // Blank: delete at once.
        assert!(matches!(
            v.edited(7, " \n".into()),
            Some(Some(Method::SetLyrics { ref text, .. })) if text.is_empty()
        ));
        // Changed: ask for the format, guessing lrc.
        assert_eq!(v.edited(7, "[00:01.00] hi\n".into()), None);
        assert!(v.layer().is_some());
        assert_eq!(v.on_key(key(KeyCode::Char('x'))), Action::Redraw);
        assert_eq!(
            v.on_key(key(KeyCode::Enter)),
            Action::Command(Method::SetLyrics {
                id: 7,
                text: "[00:01.00] hi\n".into(),
                format: LyricsFormat::Lrc
            })
        );
        assert_eq!(v.edited(7, "new words".into()), None);
        assert!(matches!(
            v.on_key(key(KeyCode::Char('l'))),
            Action::Command(Method::SetLyrics {
                format: LyricsFormat::Lrc,
                ..
            })
        ));
    }
}
