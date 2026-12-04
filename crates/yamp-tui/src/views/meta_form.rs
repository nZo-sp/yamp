//! The song modal's metadata form (`E`): title / artist / album / year / genre, sent as
//! `library.update_song` with only the changed fields.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use yamp_proto::{Method, Song, SongId};

use super::input::{FORM_TEXT_KEYS, Prompt, PromptKey};
use crate::route::{Binding, KeyPat, Phase, lookup};

const LABELS: [&str; 5] = ["title", "artist", "album", "year", "genre"];
const LABEL_WIDTH: usize = 8;

/// What a key did to the form.
#[derive(Debug, PartialEq)]
pub enum FormKey {
    Editing,
    Cancel,
    /// Submitted: the method to send (`None` = nothing changed) or why it can't be sent.
    Submit(Result<Option<Method>, String>),
}

/// The form's own keys; a field's text keys are [`super::input::FORM_TEXT_KEYS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKey {
    Next,
    Prev,
}

/// The form's field keys (help section `Song form`, before the text keys).
pub const FIELD_KEYS: &[Binding<FieldKey>] = &[Binding {
    pats: &[
        (KeyPat::any(KeyCode::Tab), FieldKey::Next),
        (KeyPat::any(KeyCode::Down), FieldKey::Next),
        (KeyPat::any(KeyCode::Up), FieldKey::Prev),
        (KeyPat::any(KeyCode::BackTab), FieldKey::Prev),
    ],
    keys: "Tab ↑↓  S-Tab",
    help: "next / previous field",
    bar: Some("field"),
}];

#[derive(Debug, Clone)]
pub struct MetaForm {
    id: SongId,
    fields: [Prompt; 5],
    /// The values the form opened with, to send only what changed.
    original: [String; 5],
    pub focus: usize,
}

impl MetaForm {
    pub fn new(song: &Song) -> Self {
        let original = [
            song.title.clone(),
            song.artist.clone().unwrap_or_default(),
            song.album.clone().unwrap_or_default(),
            song.year.map(|y| y.to_string()).unwrap_or_default(),
            song.genre.clone().unwrap_or_default(),
        ];
        Self {
            id: song.id,
            fields: std::array::from_fn(|i| Prompt::new(LABELS[i], original[i].clone())),
            original,
            focus: 0,
        }
    }

    /// A key on the form: [`FIELD_KEYS`] move between fields, else the focused field's
    /// [`FORM_TEXT_KEYS`]; a key in neither does nothing.
    pub fn on_key(&mut self, key: KeyEvent) -> FormKey {
        let n = self.fields.len();
        match lookup(&[FIELD_KEYS], key, Phase::Bubble) {
            Some(FieldKey::Next) => self.focus = (self.focus + 1) % n,
            Some(FieldKey::Prev) => self.focus = (self.focus + n - 1) % n,
            None => {
                let Some(k) = lookup(&[FORM_TEXT_KEYS], key, Phase::Bubble) else {
                    return FormKey::Editing;
                };
                return match self.fields[self.focus].on_text(k, key) {
                    PromptKey::Editing => FormKey::Editing,
                    PromptKey::Cancel => FormKey::Cancel,
                    PromptKey::Submit => FormKey::Submit(self.method()),
                };
            }
        }
        FormKey::Editing
    }

    /// `library.update_song` with the changed fields (trimmed; empty clears, year `0`).
    fn method(&self) -> Result<Option<Method>, String> {
        let changed = |i: usize| {
            let v = self.fields[i].text.trim();
            (v != self.original[i].trim()).then(|| v.to_string())
        };
        let title = changed(0);
        if title.as_deref() == Some("") {
            return Err("the title can't be empty".into());
        }
        let year = match changed(3) {
            None => None,
            Some(y) if y.is_empty() => Some(0),
            Some(y) => match y.parse::<i32>() {
                Ok(n) if (1..=9999).contains(&n) => Some(n),
                _ => return Err(format!("bad year `{y}`: use 1-9999, or empty")),
            },
        };
        let (artist, album, genre) = (changed(1), changed(2), changed(4));
        if title.is_none()
            && artist.is_none()
            && album.is_none()
            && year.is_none()
            && genre.is_none()
        {
            return Ok(None);
        }
        Ok(Some(Method::UpdateSong {
            id: self.id,
            title,
            artist,
            album,
            year,
            genre,
        }))
    }

    pub fn draw(&self, f: &mut Frame, area: Rect) {
        let block = super::block().title(" Edit metadata ");
        let inner = block.inner(area);
        let lines = self.fields.iter().enumerate().map(|(i, p)| {
            let label = Span::raw(format!(" {:<LABEL_WIDTH$}", p.label));
            let label = if i == self.focus {
                label.bold()
            } else {
                label.dim()
            };
            Line::from(vec![label, Span::raw(p.text.as_str())])
        });
        f.render_widget(Paragraph::new(lines.collect::<Vec<_>>()).block(block), area);
        let p = &self.fields[self.focus];
        let x = inner.x + (1 + LABEL_WIDTH + p.cursor()) as u16;
        let y = inner.y + self.focus as u16;
        if y < inner.bottom() {
            f.set_cursor_position(Position::new(x.min(inner.right().saturating_sub(1)), y));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn form() -> MetaForm {
        MetaForm::new(&Song {
            id: 7,
            path: "a.mp3".into(),
            title: "Old".into(),
            artist: Some("Band".into()),
            album: None,
            duration_ms: None,
            year: Some(1999),
            genre: Some("rock".into()),
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        })
    }

    /// Focuses `field` and replaces its text.
    fn set(f: &mut MetaForm, field: usize, text: &str) {
        while f.focus != field {
            f.on_key(key(KeyCode::Tab));
        }
        f.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        for c in text.chars() {
            f.on_key(key(KeyCode::Char(c)));
        }
    }

    fn submit(f: &mut MetaForm) -> Result<Option<Method>, String> {
        match f.on_key(key(KeyCode::Enter)) {
            FormKey::Submit(r) => r,
            other => panic!("not submitted: {other:?}"),
        }
    }

    #[test]
    fn sends_only_changed_fields() {
        let mut f = form();
        assert_eq!(submit(&mut f), Ok(None));
        set(&mut f, 0, " New ");
        set(&mut f, 2, "LP");
        set(&mut f, 4, "");
        set(&mut f, 1, "Band ");
        assert_eq!(
            submit(&mut f),
            Ok(Some(Method::UpdateSong {
                id: 7,
                title: Some("New".into()),
                artist: None,
                album: Some("LP".into()),
                year: None,
                genre: Some(String::new()),
            }))
        );
        // Up/BackTab wrap around.
        f.focus = 0;
        f.on_key(key(KeyCode::Up));
        assert_eq!(f.focus, 4);
        assert_eq!(f.on_key(key(KeyCode::Esc)), FormKey::Cancel);
    }

    #[test]
    fn parses_year_and_rejects_empty_title() {
        let mut f = form();
        set(&mut f, 3, "2001");
        assert!(matches!(
            submit(&mut f),
            Ok(Some(Method::UpdateSong {
                year: Some(2001),
                ..
            }))
        ));
        set(&mut f, 3, "");
        assert!(matches!(
            submit(&mut f),
            Ok(Some(Method::UpdateSong { year: Some(0), .. }))
        ));
        for bad in ["19x9", "0", "-5", "12345"] {
            set(&mut f, 3, bad);
            assert!(submit(&mut f).is_err(), "{bad}");
        }
        set(&mut f, 3, "1999");
        set(&mut f, 0, "  ");
        assert_eq!(submit(&mut f), Err("the title can't be empty".into()));
    }
}
