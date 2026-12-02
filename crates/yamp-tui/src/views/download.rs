//! Download view: the download jobs with live progress (from the store, fed by download
//! events). Searching and starting downloads happen in the search modal.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use yamp_proto::{DownloadJob, DownloadState, EnqueuePosition, Method, SongId};

use super::list_pane::{ListKey, ListPane, highlighted};
use super::{Action, fit, fmt_ms};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::state::Store;

#[derive(Debug, Default)]
pub struct Downloads {
    /// The jobs list (L1): one line per job, `provider state title`.
    pub pane: ListPane,
    /// Job ids at the last sync, newest first (the pane's items).
    ids: Vec<u64>,
    /// The connect count the jobs were fetched for; `None` forces a fetch.
    pub loaded_for: Option<u64>,
}

/// The jobs in display order (newest first).
pub fn jobs(store: &Store) -> impl Iterator<Item = &DownloadJob> {
    store.downloads.values().rev()
}

fn state_name(state: DownloadState) -> &'static str {
    match state {
        DownloadState::Queued => "queued",
        DownloadState::Running => "running",
        DownloadState::Done => "done",
        DownloadState::Failed => "failed",
    }
}

/// The line the pane filters: `provider state title` (the first three columns).
fn line(job: &DownloadJob) -> String {
    format!(
        "{} {} {}",
        job.provider,
        state_name(job.state),
        job.track.title
    )
}

impl Downloads {
    /// Call after every change to the store's jobs; the cursor stays on its job.
    pub fn sync(&mut self, store: &Store) {
        let selected = self
            .pane
            .selected_item()
            .and_then(|i| self.ids.get(i).copied());
        self.ids = store.downloads.keys().rev().copied().collect();
        let keep = selected.and_then(|id| self.ids.iter().position(|&j| j == id));
        self.pane.set_lines(jobs(store).map(line).collect(), keep);
    }

    pub fn on_key(&mut self, key: KeyEvent, store: &Store) -> Action {
        if self.pane.on_key(key) == ListKey::Moved {
            return Action::Redraw;
        }
        if self.pane.on_filter() {
            return Action::Ignored;
        }
        let Some(id) = self.selected_song(store) else {
            return Action::Ignored;
        };
        let enqueue = |position| {
            Action::Command(Method::QueueAdd {
                songs: Some(vec![id]),
                tags: None,
                position,
            })
        };
        match key.code {
            KeyCode::Enter => enqueue(EnqueuePosition::Now),
            KeyCode::Char('a') => enqueue(EnqueuePosition::End),
            KeyCode::Char('A') => enqueue(EnqueuePosition::Next),
            KeyCode::Char('i') => Action::Open(id),
            _ => Action::Ignored,
        }
    }

    /// The library song of the selected job, if it finished while we were connected.
    fn selected_song(&self, store: &Store) -> Option<SongId> {
        let id = self.ids.get(self.pane.selected_item()?)?;
        store.downloaded_songs.get(id).copied()
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, store: &Store, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Jobs));
        let [list, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.draw_jobs(f, list, store, hits, focused);
        f.render_widget(
            Line::from(" ⏎ play now · a add · A add next · i details · Ctrl-F search to download")
                .dim(),
            footer,
        );
    }

    fn draw_jobs(&self, f: &mut Frame, area: Rect, store: &Store, hits: &Hits, focused: bool) {
        let block = super::pane_block(" Downloads ", focused);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let [provider_w, state_w, title_w, detail_w] = columns(inner.width);
        let cell = |text: &str, w: u16, marks: &[usize], base: Style| {
            let cut = fit(text, usize::from(w));
            let pad = usize::from(w).saturating_sub(Line::raw(cut.as_str()).width());
            let mut spans = highlighted(&cut, marks, base);
            spans.push(Span::raw(" ".repeat(pad + 1)));
            spans
        };
        let header = Line::from(
            [
                ("Provider", provider_w),
                ("State", state_w),
                ("Title", title_w),
                ("Progress / path", detail_w),
            ]
            .iter()
            .flat_map(|&(t, w)| cell(t, w, &[], Style::new()))
            .collect::<Vec<_>>(),
        )
        .bold();
        self.pane.draw_with(
            f,
            inner,
            hits,
            ListId::Downloads,
            focused,
            "no downloads (Ctrl-F to search)",
            "",
            Some(header),
            |i, marks| {
                let Some(job) = self.ids.get(i).and_then(|id| store.downloads.get(id)) else {
                    return Line::default();
                };
                let state = state_name(job.state);
                let style = match job.state {
                    DownloadState::Queued => Style::new().dim(),
                    DownloadState::Running => Style::new().fg(Color::Yellow),
                    DownloadState::Done => Style::new().fg(Color::Green),
                    DownloadState::Failed => Style::new().fg(Color::Red),
                };
                // Split the line's marks per column (see `line`).
                let len = |t: &str| t.chars().count();
                let state_at = len(&job.provider) + 1;
                let title_at = state_at + len(state) + 1;
                let local = |start: usize, n: usize| -> Vec<usize> {
                    marks
                        .iter()
                        .filter(|&&m| m >= start && m < start + n)
                        .map(|m| m - start)
                        .collect()
                };
                let mut spans = cell(
                    &job.provider,
                    provider_w,
                    &local(0, len(&job.provider)),
                    Style::new().dim(),
                );
                spans.extend(cell(state, state_w, &local(state_at, len(state)), style));
                spans.extend(cell(
                    &job.track.title,
                    title_w,
                    &local(title_at, len(&job.track.title)),
                    Style::new(),
                ));
                let detail = match job.state {
                    DownloadState::Queued => Span::raw(""),
                    DownloadState::Running => Span::raw(progress_text(job)),
                    DownloadState::Done if store.downloaded_songs.contains_key(&job.id) => {
                        Span::raw(job.path.clone().unwrap_or_default())
                    }
                    DownloadState::Done => Span::raw(format!(
                        "{} (not in the library)",
                        job.path.as_deref().unwrap_or("")
                    ))
                    .dim(),
                    DownloadState::Failed => Span::styled(
                        job.error.clone().unwrap_or_default(),
                        Style::new().fg(Color::Red),
                    ),
                };
                let cut = fit(&detail.content, usize::from(detail_w));
                spans.push(Span::styled(cut, detail.style));
                Line::from(spans)
            },
        );
    }
}

/// Column widths for `width` cells (one-cell gaps): provider, state, title, detail.
fn columns(width: u16) -> [u16; 4] {
    let areas: [Rect; 4] = Layout::horizontal([
        Constraint::Length(8),
        Constraint::Length(8),
        Constraint::Fill(2),
        Constraint::Fill(3),
    ])
    .spacing(1)
    .areas(Rect::new(0, 0, width, 1));
    areas.map(|r| r.width)
}

/// `[#####-----]  50%  1.2 MB/s  eta 0:30`, with whatever the provider reported.
fn progress_text(job: &DownloadJob) -> String {
    const WIDTH: usize = 10;
    let p = &job.progress;
    let mut parts = Vec::new();
    if let Some(pct) = p.percent {
        let filled = ((pct.clamp(0.0, 100.0) / 100.0) * WIDTH as f32).round() as usize;
        parts.push(format!(
            "[{}{}] {pct:3.0}%",
            "#".repeat(filled),
            "-".repeat(WIDTH - filled)
        ));
    }
    if let Some(bps) = p.speed_bps {
        parts.push(format!("{:.1} MB/s", bps as f64 / 1_000_000.0));
    }
    if let Some(eta) = p.eta_secs {
        parts.push(format!("eta {}", fmt_ms(eta * 1000)));
    }
    if parts.is_empty() {
        "starting…".into()
    } else {
        parts.join("  ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use yamp_proto::{DownloadProgress, Event, RemoteTrack, Song};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn track(id: &str) -> RemoteTrack {
        RemoteTrack {
            id: id.into(),
            title: format!("title {id}"),
            uploader: None,
            duration_ms: None,
            url: None,
        }
    }

    fn job(id: u64, state: DownloadState) -> DownloadJob {
        DownloadJob {
            id,
            provider: "ytdlp".into(),
            track: track(&format!("t{id}")),
            state,
            progress: DownloadProgress::default(),
            path: None,
            error: None,
        }
    }

    fn song(id: SongId) -> Song {
        Song {
            id,
            path: "downloads/x.m4a".into(),
            title: "x".into(),
            artist: None,
            album: None,
            duration_ms: None,
            year: None,
            genre: None,
            missing: false,
            play_count: 0,
            last_played: None,
            tags: vec![],
        }
    }

    #[test]
    fn finished_jobs_can_be_enqueued() {
        let mut store = Store::default();
        store.set_downloads(vec![
            job(1, DownloadState::Done),
            job(2, DownloadState::Running),
        ]);
        store.apply(Event::DownloadFinished {
            job: Box::new(job(1, DownloadState::Done)),
            song: Some(song(42)),
        });
        let mut d = Downloads::default();
        d.sync(&store);
        // Newest first: job 2 (running) is selected and has no song.
        assert_eq!(d.on_key(key(KeyCode::Enter), &store), Action::Ignored);
        d.on_key(key(KeyCode::Down), &store);
        assert_eq!(
            d.on_key(key(KeyCode::Char('A')), &store),
            Action::Command(Method::QueueAdd {
                songs: Some(vec![42]),
                tags: None,
                position: EnqueuePosition::Next,
            })
        );
        assert_eq!(d.on_key(key(KeyCode::Char('i')), &store), Action::Open(42));
        assert_eq!(d.on_key(key(KeyCode::Char('o')), &store), Action::Ignored);

        store.set_downloads(vec![job(2, DownloadState::Running)]);
        assert!(store.downloaded_songs.is_empty());
    }

    #[test]
    fn filters_jobs_and_keeps_the_cursor_on_its_job() {
        let mut store = Store::default();
        store.set_downloads(vec![
            job(1, DownloadState::Failed),
            job(2, DownloadState::Done),
            job(3, DownloadState::Running),
        ]);
        let mut d = Downloads::default();
        d.sync(&store);
        // `/` reaches the filter row; typing filters by state (and title/provider).
        d.on_key(key(KeyCode::Char('/')), &store);
        assert!(d.pane.on_filter());
        for c in "failed".chars() {
            assert_eq!(d.on_key(key(KeyCode::Char(c)), &store), Action::Redraw);
        }
        assert_eq!(d.pane.shown(), [2]);
        assert_eq!(d.pane.query(), "failed");
        d.on_key(key(KeyCode::Esc), &store);
        d.on_key(key(KeyCode::Esc), &store);
        assert!(!d.pane.on_filter());

        // A new job (newest first) doesn't move the cursor off its job.
        d.on_key(key(KeyCode::Down), &store);
        assert_eq!(d.ids[d.pane.selected_item().unwrap()], 2);
        store.apply(Event::DownloadProgress(Box::new(job(
            4,
            DownloadState::Queued,
        ))));
        d.sync(&store);
        assert_eq!(d.ids, [4, 3, 2, 1]);
        assert_eq!(d.ids[d.pane.selected_item().unwrap()], 2);
    }

    #[test]
    fn progress_text_shows_what_is_known() {
        let mut j = job(1, DownloadState::Running);
        assert_eq!(progress_text(&j), "starting…");
        j.progress = DownloadProgress {
            percent: Some(50.0),
            speed_bps: Some(1_200_000),
            eta_secs: Some(30),
            ..Default::default()
        };
        assert_eq!(progress_text(&j), "[#####-----]  50%  1.2 MB/s  eta 0:30");
    }
}
