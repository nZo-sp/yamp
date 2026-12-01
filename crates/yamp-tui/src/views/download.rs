//! Search/Download view: provider picker, search results, and the download jobs with live
//! progress (from the store, fed by download events).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Paragraph, Row, Table, TableState};
use yamp_proto::{
    DownloadJob, DownloadState, EnqueuePosition, Method, ProviderInfo, RemoteTrack, SongId,
};

use super::input::{Prompt, PromptKey};
use super::{Action, fmt_ms};
use crate::state::Store;

/// Which list the movement and action keys apply to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pane {
    #[default]
    Results,
    Jobs,
}

#[derive(Debug, Default)]
pub struct Downloads {
    pub providers: Vec<ProviderInfo>,
    /// Index into `providers`.
    pub provider: usize,
    /// The last submitted query.
    pub query: String,
    pub results: Vec<RemoteTrack>,
    pub selected_result: usize,
    /// Index into the jobs, newest first.
    pub selected_job: usize,
    pub pane: Pane,
    pub prompt: Option<Prompt<()>>,
    /// Search request generation; replies for older generations are dropped.
    pub generation: u64,
    pub searching: bool,
    /// The connect count providers and jobs were fetched for; `None` forces a fetch.
    pub loaded_for: Option<u64>,
}

/// The jobs in display order (newest first).
pub fn jobs(store: &Store) -> impl Iterator<Item = &DownloadJob> {
    store.downloads.values().rev()
}

impl Downloads {
    pub fn set_providers(&mut self, providers: Vec<ProviderInfo>) {
        let current = self.providers.get(self.provider).map(|p| p.name.clone());
        // Keep the chosen provider if it still exists, else pick the first available one.
        self.provider = current
            .and_then(|name| providers.iter().position(|p| p.name == name))
            .or_else(|| providers.iter().position(|p| p.available))
            .unwrap_or(0);
        self.providers = providers;
    }

    pub fn set_results(&mut self, results: Vec<RemoteTrack>) {
        self.results = results;
        self.selected_result = 0;
        self.pane = Pane::Results;
    }

    pub fn has_focus(&self) -> bool {
        self.prompt.is_some()
    }

    pub fn open_search(&mut self) {
        self.prompt = Some(Prompt::new((), "search", self.query.clone()));
    }

    fn provider(&self) -> Option<&ProviderInfo> {
        self.providers.get(self.provider)
    }

    /// The search request for the current provider and query, or why there is none.
    pub fn search_method(&self) -> Result<Method, &'static str> {
        let p = self.provider().ok_or("no download provider")?;
        if !p.available {
            return Err("provider not available (is yt-dlp installed?)");
        }
        Ok(Method::ProviderSearch {
            name: p.name.clone(),
            q: self.query.clone(),
            limit: None,
        })
    }

    pub fn on_key(&mut self, key: KeyEvent, store: &Store) -> Action {
        if let Some(prompt) = &mut self.prompt {
            return match prompt.on_key(key) {
                PromptKey::Editing => Action::Redraw,
                PromptKey::Cancel => {
                    self.prompt = None;
                    Action::Redraw
                }
                PromptKey::Submit => {
                    let text = self.prompt.take().expect("checked above").text;
                    let text = text.trim();
                    if text.is_empty() {
                        return Action::Redraw;
                    }
                    self.query = text.to_string();
                    Action::Fetch
                }
            };
        }
        let len = match self.pane {
            Pane::Results => self.results.len(),
            Pane::Jobs => store.downloads.len(),
        };
        let selected = match self.pane {
            Pane::Results => &mut self.selected_result,
            Pane::Jobs => &mut self.selected_job,
        };
        *selected = (*selected).min(len.saturating_sub(1));
        match key.code {
            KeyCode::Down | KeyCode::Char('j') if *selected + 1 < len => *selected += 1,
            KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
            KeyCode::Char('g') => *selected = 0,
            KeyCode::Char('G') => *selected = len.saturating_sub(1),
            KeyCode::Char('/') => self.open_search(),
            KeyCode::Char('o') if !self.providers.is_empty() => {
                self.provider = (self.provider + 1) % self.providers.len();
            }
            KeyCode::Char('w') => {
                self.pane = match self.pane {
                    Pane::Results => Pane::Jobs,
                    Pane::Jobs => Pane::Results,
                };
            }
            _ => {
                return match self.pane {
                    Pane::Results => self.result_key(key),
                    Pane::Jobs => self.job_key(key, store),
                };
            }
        }
        Action::Redraw
    }

    fn result_key(&self, key: KeyEvent) -> Action {
        let (Some(track), Some(p)) = (self.results.get(self.selected_result), self.provider())
        else {
            return Action::Ignored;
        };
        match key.code {
            KeyCode::Enter | KeyCode::Char('d') => Action::Command(Method::DownloadAdd {
                provider: p.name.clone(),
                id: track.id.clone(),
                enqueue: None,
            }),
            _ => Action::Ignored,
        }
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
    fn selected_song(&self, store: &Store) -> Option<SongId> {
        let job = jobs(store).nth(self.selected_job)?;
        store.downloaded_songs.get(&job.id).copied()
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, store: &Store) {
        let [head, results, jobs_area, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(3),
            Constraint::Fill(2),
            Constraint::Length(1),
        ])
        .areas(area);
        self.draw_head(f, head);
        self.draw_results(f, results);
        self.draw_jobs(f, jobs_area, store);
        let help = match self.pane {
            Pane::Results => " ⏎/d download · / search · o provider · w downloads",
            Pane::Jobs => " ⏎ play now · a add · A add next · i details · w results",
        };
        match &self.prompt {
            Some(p) => p.draw(f, footer),
            None => f.render_widget(Line::from(help).dim(), footer),
        }
    }

    fn draw_head(&self, f: &mut Frame, area: Rect) {
        let provider = match self.provider() {
            None => Span::raw("none").dim(),
            Some(p) if p.available => Span::styled(p.name.clone(), Style::new().fg(Color::Cyan)),
            Some(p) => Span::styled(
                format!("{} (unavailable)", p.name),
                Style::new().fg(Color::Red),
            ),
        };
        let mut spans = vec![Span::raw(" provider: "), provider, Span::raw("   search: ")];
        if self.query.is_empty() {
            spans.push(Span::raw("—").dim());
        } else {
            spans.push(Span::styled(
                self.query.clone(),
                Style::new().fg(Color::Cyan),
            ));
        }
        if self.searching {
            spans.push(Span::raw("  searching…").dim());
        }
        f.render_widget(Line::from(spans), area);
    }

    fn block(&self, title: &'static str, pane: Pane) -> Block<'static> {
        let block = Block::bordered().title(title);
        if self.pane == pane {
            block.border_style(Style::new().fg(Color::Cyan))
        } else {
            block
        }
    }

    fn highlight(&self, pane: Pane) -> Style {
        if self.pane == pane {
            Style::new().reversed()
        } else {
            Style::new()
        }
    }

    fn draw_results(&self, f: &mut Frame, area: Rect) {
        let block = self.block(" Results ", Pane::Results);
        if self.results.is_empty() {
            let msg = if self.searching || self.query.is_empty() {
                " press / to search"
            } else {
                " no results"
            };
            f.render_widget(Paragraph::new(msg).dim().block(block), area);
            return;
        }
        let rows = self.results.iter().map(|t| {
            Row::new([
                Cell::from(t.title.clone()),
                Cell::from(t.uploader.clone().unwrap_or_default()),
                Cell::from(t.duration_ms.map(fmt_ms).unwrap_or_default()),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Fill(3),
                Constraint::Fill(2),
                Constraint::Length(8),
            ],
        )
        .header(Row::new(["Title", "Uploader", "Time"]).bold())
        .block(block)
        .row_highlight_style(self.highlight(Pane::Results));
        let mut state = TableState::default().with_selected(Some(self.selected_result));
        f.render_stateful_widget(table, area, &mut state);
    }

    fn draw_jobs(&self, f: &mut Frame, area: Rect, store: &Store) {
        let block = self.block(" Downloads ", Pane::Jobs);
        if store.downloads.is_empty() {
            f.render_widget(Paragraph::new(" no downloads").dim().block(block), area);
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
                Cell::from(Span::styled(state, style)),
                Cell::from(job.track.title.clone()),
                Cell::from(detail),
            ])
        });
        let table = Table::new(
            rows,
            [
                Constraint::Length(8),
                Constraint::Fill(2),
                Constraint::Fill(3),
            ],
        )
        .block(block)
        .row_highlight_style(self.highlight(Pane::Jobs));
        let selected = self.selected_job.min(store.downloads.len() - 1);
        let mut state = TableState::default().with_selected(Some(selected));
        f.render_stateful_widget(table, area, &mut state);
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
    use yamp_proto::{DownloadProgress, Event, Song};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn provider(name: &str, available: bool) -> ProviderInfo {
        ProviderInfo {
            name: name.into(),
            available,
        }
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
            tags: vec![],
        }
    }

    #[test]
    fn picks_first_available_provider_and_keeps_choice() {
        let mut d = Downloads::default();
        d.set_providers(vec![provider("a", false), provider("b", true)]);
        assert_eq!(d.provider, 1);
        d.on_key(key(KeyCode::Char('o')), &Store::default());
        assert_eq!(d.provider, 0);
        assert_eq!(
            d.search_method(),
            Err("provider not available (is yt-dlp installed?)")
        );
        d.set_providers(vec![provider("b", true), provider("a", false)]);
        assert_eq!(d.provider, 1, "still `a`");
    }

    #[test]
    fn search_prompt_and_download() {
        let store = Store::default();
        let mut d = Downloads::default();
        d.set_providers(vec![provider("ytdlp", true)]);
        d.on_key(key(KeyCode::Char('/')), &store);
        assert!(d.has_focus());
        d.on_key(key(KeyCode::Enter), &store);
        assert!(!d.has_focus(), "an empty query is not sent");
        d.on_key(key(KeyCode::Char('/')), &store);
        for c in " lofi ".chars() {
            d.on_key(key(KeyCode::Char(c)), &store);
        }
        assert_eq!(d.on_key(key(KeyCode::Enter), &store), Action::Fetch);
        assert_eq!(
            d.search_method(),
            Ok(Method::ProviderSearch {
                name: "ytdlp".into(),
                q: "lofi".into(),
                limit: None
            })
        );

        d.set_results(vec![track("x"), track("y")]);
        d.on_key(key(KeyCode::Char('j')), &store);
        assert_eq!(
            d.on_key(key(KeyCode::Enter), &store),
            Action::Command(Method::DownloadAdd {
                provider: "ytdlp".into(),
                id: "y".into(),
                enqueue: None,
            })
        );
        assert_eq!(d.on_key(key(KeyCode::Char('a')), &store), Action::Ignored);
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
        d.on_key(key(KeyCode::Char('w')), &store);
        assert_eq!(d.pane, Pane::Jobs);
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
