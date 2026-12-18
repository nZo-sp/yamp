//! Download section (spec 011 S4): the provider search pane (query in its filter row,
//! remote hits marked `✓` when already in the library) above the download jobs with live
//! progress (from the store, fed by download events).

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use yamp_proto::{
    DownloadJob, DownloadState, EnqueuePosition, Method, ProviderInfo, RemoteTrack, SongId,
};

use super::list_pane::{ListAction, ListKey, ListPane, highlighted, list_moves};
use super::{Action, FetchTarget, fit, fmt_ms};
use crate::app::Pane;
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, LayerId, Phase, lookup};
use crate::state::Store;
use crate::theme::Theme;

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

    /// A key on the jobs pane: the filter row's keys while there, else [`JOBS_KEYS`].
    pub fn on_key(&mut self, key: KeyEvent, store: &Store) -> Action {
        if self.pane.on_filter() {
            return self.pane.filter_action(key);
        }
        let Some(k) = lookup(&[JOBS_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        if let JobsKey::List(a) = k {
            return if self.pane.list(a) {
                Action::Redraw
            } else {
                Action::Ignored
            };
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
        match k {
            JobsKey::List(_) => Action::Ignored,
            JobsKey::PlayNow => enqueue(EnqueuePosition::Now),
            JobsKey::AddEnd => enqueue(EnqueuePosition::End),
            JobsKey::AddNext => enqueue(EnqueuePosition::Next),
            JobsKey::Info => Action::Open(id),
        }
    }

    /// The library song of the selected job, if it finished while we were connected.
    fn selected_song(&self, store: &Store) -> Option<SongId> {
        let id = self.ids.get(self.pane.selected_item()?)?;
        store.downloaded_songs.get(id).copied()
    }

    pub fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        store: &Store,
        hits: &Hits,
        focused: bool,
        theme: &Theme,
    ) {
        hits.push(area, Hit::Pane(Pane::Jobs));
        self.draw_jobs(f, area, store, hits, focused, theme);
    }

    fn draw_jobs(
        &self,
        f: &mut Frame,
        area: Rect,
        store: &Store,
        hits: &Hits,
        focused: bool,
        theme: &Theme,
    ) {
        let inner = theme.pane(f, area, " Downloads ", focused);
        let [provider_w, state_w, title_w, detail_w] = columns(inner.width);
        let cell = |text: &str, w: u16, marks: &[usize], base: Style| {
            let cut = fit(text, usize::from(w));
            let pad = usize::from(w).saturating_sub(Line::raw(cut.as_str()).width());
            let mut spans = highlighted(&cut, marks, base, theme.palette.highlight);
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
            "no downloads (search above)",
            "",
            Some(header),
            theme,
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

/// Hits per provider search.
pub const LIMIT: u32 = 10;

/// The search pane: one query, run against the chosen provider.
#[derive(Debug)]
pub struct RemoteSearch {
    pub providers: Vec<ProviderInfo>,
    /// Index into `providers`.
    pub provider: usize,
    /// The connect count `providers` was fetched for; `None` forces a fetch.
    pub providers_for: Option<u64>,
    /// The list (search mode): the query in its filter row, one line per hit.
    pub pane: ListPane,
    /// The last submitted query.
    pub query: String,
    pub remote: Vec<RemoteTrack>,
    /// The provider `remote` came from.
    pub remote_provider: String,
    /// Hits already in the library: remote id → song.
    pub in_library: HashMap<String, SongId>,
    /// Generation of the provider search; older replies are dropped.
    pub generation: u64,
    /// Generation of the in-library lookups.
    pub lookup_generation: u64,
    pub loading: bool,
    /// Why there are no results (provider missing, search failed).
    pub error: Option<String>,
    /// What the lookups were made for (library revision, connect count).
    pub looked_up_for: Option<(u64, u64)>,
}

impl Default for RemoteSearch {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            provider: 0,
            providers_for: None,
            pane: ListPane::search(),
            query: String::new(),
            remote: Vec::new(),
            remote_provider: String::new(),
            in_library: HashMap::new(),
            generation: 0,
            lookup_generation: 0,
            loading: false,
            error: None,
            looked_up_for: None,
        }
    }
}

/// What the cursor's hit stands for.
#[derive(Debug, PartialEq)]
enum Target<'a> {
    /// Already in the library (`✓`).
    Song(SongId),
    Remote(&'a RemoteTrack),
}

impl RemoteSearch {
    pub fn set_providers(&mut self, providers: Vec<ProviderInfo>) {
        let current = self.providers.get(self.provider).map(|p| p.name.clone());
        // Keep the chosen provider if it still exists, else pick the first available one.
        self.provider = current
            .and_then(|name| providers.iter().position(|p| p.name == name))
            .or_else(|| providers.iter().position(|p| p.available))
            .unwrap_or(0);
        self.providers = providers;
    }

    /// Replaces one provider status delivered by a `provider_changed` event.
    pub fn update_provider(&mut self, provider: ProviderInfo) {
        if let Some(current) = self.providers.iter_mut().find(|p| p.name == provider.name) {
            *current = provider;
        } else {
            self.providers.push(provider);
        }
        self.provider = self.provider.min(self.providers.len().saturating_sub(1));
    }

    pub fn current_provider(&self) -> Option<&ProviderInfo> {
        self.providers.get(self.provider)
    }

    pub fn provider_named(&self, name: &str) -> Option<&ProviderInfo> {
        self.providers.iter().find(|p| p.name == name)
    }

    /// Looks up a remote hit in the library: its id appears in the file name as `[id]`.
    pub fn lookup_method(id: &str) -> Method {
        Method::Songs {
            q: Some(format!("[{id}]")),
            tags: None,
            sort: yamp_proto::SongSort::Default,
            played: None,
            limit: Some(1),
            offset: None,
        }
    }

    /// The provider search for the current provider (remembered for the hit actions), or
    /// why there is none.
    pub fn remote_method(&mut self) -> Result<Method, &'static str> {
        let p = self.current_provider().ok_or(NO_PROVIDERS)?;
        if !p.available {
            return Err("provider not available (see its message; u updates it)");
        }
        let name = p.name.clone();
        self.remote_provider = name.clone();
        Ok(Method::ProviderSearch {
            name,
            q: self.query.clone(),
            limit: Some(LIMIT),
        })
    }

    /// New hits: the cursor goes to the first one.
    pub fn set_remote(&mut self, tracks: Vec<RemoteTrack>) {
        self.remote = tracks;
        self.in_library
            .retain(|id, _| self.remote.iter().any(|t| &t.id == id));
        let lines = self.remote.iter().map(hit_line).collect();
        self.pane.set_lines(lines, Some(0));
    }

    /// The result of a lookup for hit `id`.
    pub fn mark(&mut self, id: String, song: Option<SongId>) {
        match song {
            Some(s) => self.in_library.insert(id, s),
            None => self.in_library.remove(&id),
        };
    }

    fn target(&self) -> Option<Target<'_>> {
        let t = self.remote.get(self.pane.selected_item()?)?;
        Some(match self.in_library.get(&t.id) {
            Some(id) => Target::Song(*id),
            None => Target::Remote(t),
        })
    }

    /// `⏎` on the filter row submits the query (→ [`Action::Fetch`]); `o` picks the next
    /// provider (and searches again), `u` updates it (unless an update is running); on a
    /// hit `⏎`/`a`/`A` download and enqueue (a `✓` hit is enqueued at once), `d` downloads
    /// only, `i` opens a `✓` hit's song.
    pub fn on_key(&mut self, key: KeyEvent) -> Action {
        if self.pane.on_filter() {
            return match self.pane.filter_key(key) {
                ListKey::Moved => Action::Redraw,
                ListKey::Submit => self.submit(),
                ListKey::Ignored => Action::Ignored,
            };
        }
        let Some(k) = lookup(&[SEARCH_KEYS], key, Phase::Bubble) else {
            return Action::Ignored;
        };
        match k {
            SearchKey::List(a) => {
                return if self.pane.list(a) {
                    Action::Redraw
                } else {
                    Action::Ignored
                };
            }
            SearchKey::Provider if !self.providers.is_empty() => {
                self.provider = (self.provider + 1) % self.providers.len();
                return if self.query.is_empty() {
                    Action::Redraw
                } else {
                    self.set_remote(Vec::new());
                    Action::Fetch(FetchTarget::Search)
                };
            }
            SearchKey::Update => {
                return match self.current_provider() {
                    Some(p) if !p.update.as_ref().is_some_and(|u| u.running) => {
                        Action::Command(Method::ProviderUpdate {
                            name: p.name.clone(),
                        })
                    }
                    _ => Action::Ignored,
                };
            }
            _ => {}
        }
        let Some(target) = self.target() else {
            return Action::Ignored;
        };
        let position = match k {
            SearchKey::PlayNow => Some(EnqueuePosition::Now),
            SearchKey::AddEnd => Some(EnqueuePosition::End),
            SearchKey::AddNext => Some(EnqueuePosition::Next),
            SearchKey::DownloadOnly => None,
            SearchKey::Info => {
                return match target {
                    Target::Song(id) => Action::Open(id),
                    Target::Remote(_) => Action::Ignored,
                };
            }
            _ => return Action::Ignored,
        };
        match (target, position) {
            (Target::Song(id), Some(position)) => Action::Command(Method::QueueAdd {
                songs: Some(vec![id]),
                tags: None,
                position,
            }),
            (Target::Song(_), None) => {
                Action::Notice(crate::notice::Level::Info, "already in the library".into())
            }
            (Target::Remote(t), enqueue) => Action::Command(Method::DownloadAdd {
                provider: self.remote_provider.clone(),
                id: t.id.clone(),
                enqueue,
            }),
        }
    }

    /// `⏎` in the search field: search for the trimmed query (a blank one only redraws).
    fn submit(&mut self) -> Action {
        let q = self.pane.query().trim().to_string();
        if q.is_empty() {
            return Action::Redraw;
        }
        self.query = q;
        self.set_remote(Vec::new());
        self.in_library.clear();
        Action::Fetch(FetchTarget::Search)
    }

    /// The provider line, dim right of the filter row: name, version, message, and the
    /// running update's progress or the last update's error.
    fn info(&self) -> String {
        let Some(p) = self.current_provider() else {
            return match self.providers_for {
                Some(_) => NO_PROVIDERS.into(),
                None => String::new(),
            };
        };
        let mut text = format!("o provider: {}", p.name);
        if let Some(v) = &p.version {
            text.push_str(&format!(" {v}"));
        }
        if !p.available {
            text.push_str(" (unavailable)");
        }
        match &p.update {
            Some(u) if u.running => {
                text.push_str(&format!(" · {}", update_progress(&u.progress)));
            }
            Some(u) => {
                let error = u.error.as_deref().unwrap_or("unknown error");
                text.push_str(&format!(" · update failed: {error}"));
            }
            None => {}
        }
        if let Some(m) = &p.message {
            text.push_str(&format!(" · {m}"));
        }
        text
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, hits: &Hits, focused: bool, theme: &Theme) {
        hits.push(area, Hit::Pane(Pane::Search));
        let title = match self.remote_provider.as_str() {
            "" => " Search ".to_string(),
            p => format!(" Search ({p}) "),
        };
        let inner = theme.pane(f, area, title, focused);
        let empty = if let Some(e) = &self.error {
            format!("⚠ {e}")
        } else if self.providers.is_empty() && self.providers_for.is_some() {
            NO_PROVIDERS.into()
        } else if self.loading {
            "searching…".into()
        } else if self.query.is_empty() {
            "type a query and press ⏎".into()
        } else {
            "no results".into()
        };
        let [mark_w, title_w, uploader_w, time_w] = search_columns(inner.width);
        let header = Line::from(vec![
            Span::raw(" ".repeat(usize::from(mark_w) + 1)),
            Span::raw(format!("{:w$} ", "Title", w = usize::from(title_w))),
            Span::raw(format!("{:w$} ", "Uploader", w = usize::from(uploader_w))),
            Span::raw(format!("{:>w$}", "Time", w = usize::from(time_w))),
        ])
        .bold();
        let header = (!self.remote.is_empty()).then_some(header);
        self.pane.draw_with(
            f,
            inner,
            hits,
            ListId::Search,
            focused,
            &empty,
            &self.info(),
            header,
            theme,
            |i, _| {
                let Some(t) = self.remote.get(i) else {
                    return Line::default();
                };
                let mark = if self.in_library.contains_key(&t.id) {
                    Span::styled("✓", Style::new().fg(Color::Green))
                } else {
                    Span::raw(" ")
                };
                let pad = |text: &str, w: u16| {
                    let cut = fit(text, usize::from(w));
                    let n = usize::from(w).saturating_sub(Line::raw(cut.as_str()).width());
                    format!("{cut}{} ", " ".repeat(n))
                };
                let time = t.duration_ms.map(fmt_ms).unwrap_or_default();
                Line::from(vec![
                    mark,
                    Span::raw(" "),
                    Span::raw(pad(&t.title, title_w)),
                    Span::styled(
                        pad(t.uploader.as_deref().unwrap_or(""), uploader_w),
                        Style::new().dim(),
                    ),
                    Span::raw(format!("{time:>w$}", w = usize::from(time_w))),
                ])
            },
        );
    }
}

/// Shown when the daemon has no download providers.
const NO_PROVIDERS: &str = "no download providers configured (see docs/providers.md)";

/// A running update's progress text, e.g. `updating 42%`.
fn update_progress(progress: &yamp_proto::DownloadProgress) -> String {
    if let Some(percent) = progress.percent {
        format!("updating {percent:.0}%")
    } else if let (Some(done), Some(total)) = (progress.downloaded_bytes, progress.total_bytes) {
        format!("updating {done}/{total}")
    } else {
        "updating…".into()
    }
}

/// The line of a hit (what the pane holds; search mode doesn't match on it).
fn hit_line(t: &RemoteTrack) -> String {
    format!("{} — {}", t.title, t.uploader.as_deref().unwrap_or(""))
}

/// Column widths of the search pane (one-cell gaps): mark, title, uploader, time.
fn search_columns(width: u16) -> [u16; 4] {
    let areas: [Rect; 4] = Layout::horizontal([
        Constraint::Length(1),
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Length(7),
    ])
    .spacing(1)
    .areas(Rect::new(0, 0, width, 1));
    areas.map(|r| r.width)
}

/// Draws the Download section: the search pane on top, the jobs below.
pub fn draw_view(f: &mut Frame, area: Rect, app: &crate::app::App) {
    let [top, bottom] =
        Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(area);
    app.search
        .draw(f, top, &app.hits, app.focused(Pane::Search), &app.theme);
    app.downloads.draw(
        f,
        bottom,
        &app.store,
        &app.hits,
        app.focused(Pane::Jobs),
        &app.theme,
    );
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchKey {
    List(ListAction),
    Provider,
    PlayNow,
    AddEnd,
    AddNext,
    DownloadOnly,
    Info,
    /// `u`: update the current provider.
    Update,
}

/// The search pane's table (help section `Search`).
pub const SEARCH_KEYS: &[Binding<SearchKey>] = &[
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            SearchKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "edit the query (⏎ searches)",
        bar: Some("query"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('o')), SearchKey::Provider)],
        keys: "o",
        help: "next provider (searches again)",
        bar: Some("provider"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('u')), SearchKey::Update)],
        keys: "u",
        help: "update the provider",
        bar: Some("update"),
    },
    Binding {
        pats: list_moves!(SearchKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Enter), SearchKey::PlayNow),
            (KeyPat::any(KeyCode::Char('a')), SearchKey::AddEnd),
            (KeyPat::any(KeyCode::Char('A')), SearchKey::AddNext),
        ],
        keys: "⏎  a  A",
        help: "download + play now / end / next",
        bar: Some("play/end/next"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('d')), SearchKey::DownloadOnly)],
        keys: "d",
        help: "download only",
        bar: Some("download"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('i')), SearchKey::Info)],
        keys: "i",
        help: "✓ hit (in the library): song details",
        bar: Some("info"),
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobsKey {
    List(ListAction),
    PlayNow,
    AddEnd,
    AddNext,
    Info,
}

/// The downloads pane's table (help section `Download`).
pub const JOBS_KEYS: &[Binding<JobsKey>] = &[
    Binding {
        pats: list_moves!(JobsKey::List),
        keys: "↑↓  g G  PgUp PgDn",
        help: "move",
        bar: None,
    },
    Binding {
        pats: &[(
            KeyPat::plain(KeyCode::Char('/')),
            JobsKey::List(ListAction::Filter),
        )],
        keys: "/",
        help: "filter the jobs (provider, state, title)",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Enter), JobsKey::PlayNow),
            (KeyPat::any(KeyCode::Char('a')), JobsKey::AddEnd),
            (KeyPat::any(KeyCode::Char('A')), JobsKey::AddNext),
        ],
        keys: "⏎  a  A",
        help: "finished: play now / add at end / next",
        bar: Some("play/end/next"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Char('i')), JobsKey::Info)],
        keys: "i",
        help: "finished: song details",
        bar: Some("info"),
    },
];

/// The downloads pane (spec 024 `Pane(Jobs)`); on its filter row the `Filter` layer has
/// the keys.
impl KeyLayer for Downloads {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, ctx: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        Downloads::on_key(self, key, ctx.store).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane.on_filter().then_some(LayerId::Filter(Pane::Jobs))
    }
}

/// The search pane (spec 024 `Pane(Search)`); in the search field [`SearchField`] has the
/// keys.
impl KeyLayer for RemoteSearch {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture || self.child().is_some() {
            return Flow::Pass;
        }
        RemoteSearch::on_key(self, key).or_pass()
    }
    fn child(&self) -> Option<LayerId> {
        self.pane
            .on_filter()
            .then_some(LayerId::Filter(Pane::Search))
    }
}

/// The search field, the Search pane's filter row (spec 024 `Filter(Search)`): typing
/// edits the query, `⏎` searches. Like other filter rows it doesn't block.
pub struct SearchField<'a>(pub &'a mut RemoteSearch);

impl KeyLayer for SearchField<'_> {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.0.on_key(key).or_pass()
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
            provider: "example".into(),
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

    #[test]
    fn u_updates_the_provider_unless_running() {
        let mut s = RemoteSearch::default();
        s.set_providers(vec![ProviderInfo {
            name: "example".into(),
            ..Default::default()
        }]);
        s.set_remote(vec![track("r1")]);
        s.on_key(key(KeyCode::Down));
        assert_eq!(
            s.on_key(key(KeyCode::Char('u'))),
            Action::Command(Method::ProviderUpdate {
                name: "example".into(),
            })
        );
        s.update_provider(ProviderInfo {
            name: "example".into(),
            update: Some(yamp_proto::ProviderUpdate {
                running: true,
                ..Default::default()
            }),
            ..Default::default()
        });
        assert_eq!(s.on_key(key(KeyCode::Char('u'))), Action::Ignored);
    }

    #[test]
    fn provider_line() {
        let mut s = RemoteSearch::default();
        assert_eq!(s.info(), "");
        s.providers_for = Some(1);
        assert_eq!(s.info(), NO_PROVIDERS);
        s.set_providers(vec![ProviderInfo {
            name: "example".into(),
            available: false,
            version: Some("1.2".into()),
            message: Some("tool missing".into()),
            update: Some(yamp_proto::ProviderUpdate {
                running: true,
                progress: DownloadProgress {
                    percent: Some(42.0),
                    ..Default::default()
                },
                error: None,
            }),
        }]);
        assert_eq!(
            s.info(),
            "o provider: example 1.2 (unavailable) · updating 42% · tool missing"
        );
        s.update_provider(ProviderInfo {
            name: "example".into(),
            available: true,
            update: Some(yamp_proto::ProviderUpdate {
                running: false,
                error: Some("offline".into()),
                ..Default::default()
            }),
            ..Default::default()
        });
        assert_eq!(s.info(), "o provider: example · update failed: offline");
    }

    fn submitted(q: &str) -> RemoteSearch {
        let mut s = RemoteSearch::default();
        s.set_providers(vec![
            ProviderInfo {
                name: "example".into(),
                available: true,
                ..Default::default()
            },
            ProviderInfo {
                name: "other".into(),
                available: false,
                ..Default::default()
            },
        ]);
        for c in q.chars() {
            s.on_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            s.on_key(key(KeyCode::Enter)),
            Action::Fetch(FetchTarget::Search)
        );
        s.remote_method().unwrap();
        s
    }

    #[test]
    fn submit_builds_the_provider_search() {
        let mut s = submitted(" lofi ");
        assert_eq!(
            s.remote_method(),
            Ok(Method::ProviderSearch {
                name: "example".into(),
                q: "lofi".into(),
                limit: Some(LIMIT)
            })
        );
        assert_eq!(
            RemoteSearch::lookup_method("abc"),
            Method::Songs {
                q: Some("[abc]".into()),
                tags: None,
                sort: yamp_proto::SongSort::Default,
                played: None,
                limit: Some(1),
                offset: None
            }
        );
        // A blank query searches nothing.
        let mut blank = RemoteSearch::default();
        blank.on_key(key(KeyCode::Char(' ')));
        assert_eq!(blank.on_key(key(KeyCode::Enter)), Action::Redraw);
        // `o` on the results: next provider, searched again.
        assert_eq!(
            s.on_key(key(KeyCode::Char('o'))),
            Action::Fetch(FetchTarget::Search)
        );
        assert_eq!(
            s.remote_method(),
            Err("provider not available (see its message; u updates it)")
        );
    }

    #[test]
    fn actions_for_remote_and_marked_hits() {
        let mut s = submitted("x");
        s.set_remote(vec![track("r1"), track("r2")]);
        let download = |id: &str, enqueue| {
            Action::Command(Method::DownloadAdd {
                provider: "example".into(),
                id: id.into(),
                enqueue,
            })
        };
        assert_eq!(
            s.on_key(key(KeyCode::Enter)),
            download("r1", Some(EnqueuePosition::Now))
        );
        assert_eq!(
            s.on_key(key(KeyCode::Char('a'))),
            download("r1", Some(EnqueuePosition::End))
        );
        assert_eq!(
            s.on_key(key(KeyCode::Char('A'))),
            download("r1", Some(EnqueuePosition::Next))
        );
        assert_eq!(s.on_key(key(KeyCode::Char('d'))), download("r1", None));
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Ignored);

        // A marked hit acts like the library song.
        s.mark("r1".into(), Some(9));
        assert_eq!(
            s.on_key(key(KeyCode::Char('A'))),
            Action::Command(Method::QueueAdd {
                songs: Some(vec![9]),
                tags: None,
                position: EnqueuePosition::Next,
            })
        );
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Open(9));
        assert!(matches!(
            s.on_key(key(KeyCode::Char('d'))),
            Action::Notice(..)
        ));
        s.mark("r1".into(), None);
        assert_eq!(s.on_key(key(KeyCode::Char('i'))), Action::Ignored);

        // New results drop markers of hits no longer shown; `/` back to the field.
        s.mark("r2".into(), Some(3));
        s.set_remote(vec![track("r3")]);
        assert!(s.in_library.is_empty());
        s.on_key(key(KeyCode::Char('/')));
        assert!(s.pane.on_filter());
        assert_eq!(s.on_key(key(KeyCode::Char('d'))), Action::Redraw, "typed");
    }

    #[test]
    fn marker_is_drawn_for_hits_in_the_library() {
        let mut s = submitted("x");
        s.set_remote(vec![track("r1"), track("r2")]);
        s.mark("r2".into(), Some(3));
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(50, 8)).unwrap();
        t.draw(|f| s.draw(f, f.area(), &Hits::default(), true, &Theme::default()))
            .unwrap();
        let buf = t.backend().buffer();
        let rows: Vec<String> = (0..8)
            .map(|y| (0..50).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        let r1 = rows.iter().find(|r| r.contains("title r1")).unwrap();
        let r2 = rows.iter().find(|r| r.contains("title r2")).unwrap();
        assert!(!r1.contains('✓') && r2.contains('✓'), "{rows:#?}");
        assert!(
            rows.iter().any(|r| r.contains("provider: example")),
            "{rows:#?}"
        );
    }
}
