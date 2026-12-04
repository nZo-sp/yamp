//! The dependency modal (spec 026 WMD9): a consent dialog for a missing provider
//! component. `⏎` starts `providers.install` and shows its progress; `Esc` closes it,
//! cancelling a running install. After the install the app retries the operation once.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use yamp_proto::ProviderInfo;

use crate::route::{Binding, KeyPat, Phase, lookup};

/// What to do once the component is installed.
#[derive(Debug, Clone, PartialEq)]
pub enum Retry {
    /// Run the search pane's query.
    Search,
    /// Send this command again (a `downloads.add`).
    Command(yamp_proto::Method),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DependencyModal {
    /// The provider to install into.
    pub provider: String,
    /// The `providers.install` component (`ytdlp`, `ffmpeg`).
    pub component: String,
    pub retry: Retry,
    /// Why the last `providers.install` request failed (the install's own failures come
    /// with the provider status).
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyKey {
    Download,
    Cancel,
}

/// The modal's table (no help section: the dialog says it). Other keys are blocked.
pub const DEPENDENCY_KEYS: &[Binding<DependencyKey>] = &[
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), DependencyKey::Download)],
        keys: "⏎",
        help: "download the missing component",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), DependencyKey::Cancel)],
        keys: "Esc",
        help: "close (cancels a running download)",
        bar: None,
    },
];

/// The user-facing name of a component.
pub fn component_name(component: &str) -> &str {
    match component {
        "ytdlp" => "yt-dlp",
        c => c,
    }
}

/// What the modal shows, from the provider status.
#[derive(Debug, PartialEq)]
enum Stage<'a> {
    Asking,
    Running(&'a yamp_proto::DownloadProgress),
    Failed(&'a str),
}

impl DependencyModal {
    pub fn new(provider: String, component: &str, retry: Retry) -> Self {
        Self {
            provider,
            component: component.into(),
            retry,
            error: None,
        }
    }

    /// The provider's install of this component, if any.
    fn install<'a>(&self, p: Option<&'a ProviderInfo>) -> Option<&'a yamp_proto::ProviderInstall> {
        p?.install
            .as_ref()
            .filter(|i| i.component == self.component)
    }

    /// Whether this component's install is running.
    pub fn running(&self, p: Option<&ProviderInfo>) -> bool {
        self.install(p).is_some_and(|i| i.running)
    }

    fn stage<'a>(&'a self, p: Option<&'a ProviderInfo>) -> Stage<'a> {
        match self.install(p) {
            Some(i) if i.running => Stage::Running(&i.progress),
            _ => match self.error.as_deref() {
                Some(e) => Stage::Failed(e),
                // A cancel was the user's own choice, not a failure.
                None => match self
                    .install(p)
                    .and_then(|i| i.error.as_deref())
                    .filter(|e| *e != "cancelled")
                {
                    Some(e) => Stage::Failed(e),
                    None => Stage::Asking,
                },
            },
        }
    }

    /// The key's meaning: `Some(true)` download (not while running), `Some(false)`
    /// close, `None` blocked.
    pub fn answer(&self, key: KeyEvent, p: Option<&ProviderInfo>) -> Option<bool> {
        match lookup(&[DEPENDENCY_KEYS], key, Phase::Bubble)? {
            DependencyKey::Download if self.running(p) => None,
            DependencyKey::Download => Some(true),
            DependencyKey::Cancel => Some(false),
        }
    }

    /// Centred in `area`, over the backdrop.
    pub fn draw(&self, f: &mut Frame, area: Rect, p: Option<&ProviderInfo>) {
        let name = component_name(&self.component);
        let question = format!("{name} is not installed. Download a managed copy?");
        let (status, hint) = match self.stage(p) {
            Stage::Asking => (
                Line::raw(""),
                super::hints(&[("⏎", "download"), ("Esc", "cancel")]),
            ),
            Stage::Running(progress) => (
                Line::styled(
                    super::download::install_progress(&self.component, progress),
                    Style::new().fg(Color::Cyan),
                ),
                super::hints(&[("Esc", "cancel the download")]),
            ),
            Stage::Failed(e) => (
                Line::styled(
                    format!("install failed: {e}"),
                    Style::new().fg(Color::Red).bold(),
                ),
                super::hints(&[("⏎", "retry"), ("Esc", "cancel")]),
            ),
        };
        let width = 60.min(area.width);
        let [r] = Layout::horizontal([Constraint::Length(width)])
            .flex(Flex::Center)
            .areas(area);
        let [r] = Layout::vertical([Constraint::Length(6)])
            .flex(Flex::Center)
            .areas(r);
        let inner = super::floating(f, area, r, &format!(" {name} needed "));
        let text = vec![
            Line::styled(question, Style::new().fg(Color::Yellow).bold()).centered(),
            status.centered(),
            Line::raw(""),
            hint.centered(),
        ];
        f.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn provider(install: Option<yamp_proto::ProviderInstall>) -> ProviderInfo {
        ProviderInfo {
            name: "ytdlp".into(),
            available: false,
            source: None,
            version: None,
            js_runtime: None,
            ffmpeg: None,
            message: None,
            installable: vec!["ytdlp".into()],
            install,
        }
    }

    fn install(running: bool, error: Option<&str>) -> yamp_proto::ProviderInstall {
        yamp_proto::ProviderInstall {
            component: "ytdlp".into(),
            running,
            progress: yamp_proto::DownloadProgress {
                percent: Some(42.0),
                downloaded_bytes: None,
                total_bytes: None,
                speed_bps: None,
                eta_secs: None,
            },
            error: error.map(Into::into),
        }
    }

    #[test]
    fn keys_and_stages() {
        let m = DependencyModal::new("ytdlp".into(), "ytdlp", Retry::Search);
        let idle = provider(None);
        assert_eq!(m.stage(Some(&idle)), Stage::Asking);
        assert_eq!(m.answer(key(KeyCode::Enter), Some(&idle)), Some(true));
        assert_eq!(m.answer(key(KeyCode::Esc), Some(&idle)), Some(false));
        assert_eq!(m.answer(key(KeyCode::Char('x')), Some(&idle)), None);

        let running = provider(Some(install(true, None)));
        assert!(matches!(m.stage(Some(&running)), Stage::Running(_)));
        assert_eq!(m.answer(key(KeyCode::Enter), Some(&running)), None);
        assert_eq!(m.answer(key(KeyCode::Esc), Some(&running)), Some(false));

        let failed = provider(Some(install(false, Some("checksum mismatch"))));
        assert_eq!(m.stage(Some(&failed)), Stage::Failed("checksum mismatch"));
        assert_eq!(m.answer(key(KeyCode::Enter), Some(&failed)), Some(true));

        let cancelled = provider(Some(install(false, Some("cancelled"))));
        assert_eq!(m.stage(Some(&cancelled)), Stage::Asking);

        // Another component's install isn't this modal's.
        let mut other = install(true, None);
        other.component = "ffmpeg".into();
        assert_eq!(m.stage(Some(&provider(Some(other)))), Stage::Asking);
    }
}
