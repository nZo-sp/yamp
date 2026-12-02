//! Download view: the download jobs with live progress (from the store, fed by download
//! events). Searching and starting downloads happen in the search modal.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table, TableState};
use yamp_proto::{DownloadJob, DownloadState, EnqueuePosition, Method, SongId};

use super::{Action, fmt_ms, table_rows};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::state::Store;

#[derive(Debug, Default)]
pub struct Downloads {
    /// Index into the jobs, newest first.
    pub selected: usize,
    /// The connect count the jobs were fetched for; `None` forces a fetch.
    pub loaded_for: Option<u64>,
}

/// The jobs in display order (newest first).
pub fn jobs(store: &Store) -> impl Iterator<Item = &DownloadJob> {
    store.downloads.values().rev()
}

impl Downloads {
    pub fn on_key(&mut self, key: KeyEvent, store: &Store) -> Action {
        let len = store.downloads.len();
        self.selected = self.selected.min(len.saturating_sub(1));
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if self.selected + 1 < len => self.selected += 1,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('g') => self.selected = 0,
            KeyCode::Char('G') => self.selected = len.saturating_sub(1),
            _ => return self.job_key(key, store),
        }
        Action::Redraw
    }

    fn job_key(&self, key: KeyEvent, store: &Store) -> Action {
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
    /// Moves the cursor to job row `i` (mouse); false if there is no such row.
    pub fn select(&mut self, i: usize, store: &Store) -> bool {
        let ok = i < store.downloads.len();
        if ok {
            self.selected = i;
        }
        ok
    }

    fn selected_song(&self, store: &Store) -> Option<SongId> {
        let job = jobs(store).nth(self.selected)?;
        store.downloaded_songs.get(&job.id).copied()
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, store: &Store, hits: &Hits, focused: bool) {
        hits.push(area, Hit::Pane(Pane::Jobs));
        let [list, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.draw_jobs(f, list, store, hits, focused);
        f.render_widget(
            Line::from(" ⏎ play now · a add · A add next · i details · / search to download").dim(),
            footer,
        );
    }

    fn draw_jobs(&self, f: &mut Frame, area: Rect, store: &Store, hits: &Hits, focused: bool) {
        let block = super::pane_block(" Downloads ", focused);
        if store.downloads.is_empty() {
            f.render_widget(
                Paragraph::new(" no downloads (press / to search)")
                    .dim()
                    .block(block),
                area,
            );
            return;
        }
        let rows = jobs(store).map(|job| {
            let (state, style) = match job.state {
                DownloadState::Queued => ("queued", Style::new().dim()),
                DownloadState::Running => ("running", Style::new().fg(Color::Yellow)),
                DownloadState::Done => ("done", Style::new().fg(Color::Green)),
                DownloadState::Failed => ("failed", Style::new().fg(Color::Red)),
            };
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
            Row::new([
                Cell::from(job.provider.clone()).dim(),
                Cell::from(Span::styled(state, style)),
                Cell::from(job.track.title.clone()),
                Cell::from(detail),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Fill(2),
                Constraint::Fill(3),
            ],
        )
        .header(Row::new(["Provider", "State", "Title", "Progress / path"]).bold())
        .block(block)
        .row_highlight_style(Style::new().reversed());
        let selected = self.selected.min(store.downloads.len() - 1);
        let mut state = TableState::default().with_selected(Some(selected));
        f.render_stateful_widget(table, area, &mut state);
        let first = state.offset();
        hits.push(
            table_rows(area),
            Hit::List {
                list: ListId::Downloads,
                first,
            },
        );
    }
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
        // Newest first: job 2 (running) is selected and has no song.
        assert_eq!(d.on_key(key(KeyCode::Enter), &store), Action::Ignored);
        d.on_key(key(KeyCode::Char('j')), &store);
        assert_eq!(
            d.on_key(key(KeyCode::Char('A')), &store),
            Action::Command(Method::QueueAdd {
                songs: Some(vec![42]),
                tags: None,
                position: EnqueuePosition::Next,
            })
        );
        assert_eq!(d.on_key(key(KeyCode::Char('i')), &store), Action::Open(42));

        // Search keys are gone from this view.
        assert_eq!(d.on_key(key(KeyCode::Char('/')), &store), Action::Ignored);
        assert_eq!(d.on_key(key(KeyCode::Char('o')), &store), Action::Ignored);

        store.set_downloads(vec![job(2, DownloadState::Running)]);
        assert!(store.downloaded_songs.is_empty());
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
