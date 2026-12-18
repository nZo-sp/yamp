//! Safety net for the key routing (spec 024): golden files for the key bar in every
//! context and the help overlay, and a routing matrix (each target layer × representative
//! keys) that records what each key does today.
//!
//! Goldens live in `crates/yamp-tui/testdata/`. To (re)write them after an intended
//! change: `UPDATE_GOLDEN=1 cargo test -p yamp-tui routing_tests`, then review the diff.

use super::test_support::{
    alt, ctrl, daemon_settings, detail, key, lyrics_detail, playing_status, playlist, remote,
    render, rows, song,
};
use super::*;
use crate::views::list_pane::ListPane;
use tokio::sync::mpsc::UnboundedReceiver;

type Requests = UnboundedReceiver<(Method, Tag)>;

/// Compares `actual` with `testdata/<name>.txt`; `UPDATE_GOLDEN=1` writes it instead.
fn golden(name: &str, actual: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (run with UPDATE_GOLDEN=1 to create it)",
            path.display()
        )
    });
    if expected != actual {
        let first = expected
            .lines()
            .zip(actual.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(expected.lines().count().min(actual.lines().count()));
        panic!(
            "{} differs from the golden at line {}:\n  golden: {:?}\n  actual: {:?}\n\
             (UPDATE_GOLDEN=1 rewrites it if the change is intended)",
            path.display(),
            first + 1,
            expected.lines().nth(first),
            actual.lines().nth(first),
        );
    }
}

/// An attached (not owning) app, connected, with a queue, library songs, plain lyrics,
/// daemon settings and a paused song; drawn once in the full layout so the lyrics pane
/// is shown. Requests are captured.
fn base() -> (App, Requests) {
    let (client, rx) = Client::capture();
    let mut app = App::new(client, None);
    app.store.conn = Conn::Connected;
    app.store.status = Some(playing_status(yamp_proto::PlaybackState::Paused, false));
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1), song(2)],
    };
    app.queue_view.sync(&app.store.queue);
    app.library.set_songs(vec![song(1), song(2), song(3)]);
    app.daemon_settings = Some(daemon_settings(true));
    let text: Vec<String> = (1..=40).map(|i| format!("line {i}")).collect();
    app.on_reply(
        Tag::CurrentLyrics(1),
        lyrics_detail(1, &text.join("\n"), yamp_proto::LyricsFormat::Plain),
    );
    render(&app, 100, 30);
    (app, rx)
}

/// The routing targets: a name and how to get there from [`base`].
type Setup = fn(&mut App);

const TARGETS: &[(&str, Setup)] = &[
    ("Queue", |_| {}),
    ("Queue/Filter", |a| {
        a.on_key(key(KeyCode::Char('/')));
    }),
    ("Lyrics", |a| a.focus[0] = Pane::Lyrics),
    ("Library", |a| a.switch_view(View::Library)),
    ("Library/Filter", |a| {
        a.switch_view(View::Library);
        a.on_key(key(KeyCode::Char('/')));
    }),
    ("Playlists", |a| {
        a.switch_view(View::Playlists);
        a.store.playlists = vec![playlist(1, "mix"), playlist(2, "road")];
        a.playlists.sync(&a.store.playlists);
    }),
    ("Playlists/Name", |a| {
        a.switch_view(View::Playlists);
        a.store.playlists = vec![playlist(1, "mix")];
        a.playlists.sync(&a.store.playlists);
        a.on_key(key(KeyCode::Char('r')));
    }),
    ("Search field", |a| a.switch_view(View::Download)),
    ("Search", |a| {
        a.switch_view(View::Download);
        a.on_reply(
            Tag::Providers,
            Ok(serde_json::json!([{"name": "example", "available": true}])),
        );
        a.on_key(key(KeyCode::Char('x')));
        a.on_key(key(KeyCode::Enter));
        let generation = a.search.generation;
        a.on_reply(
            Tag::FindRemote(generation),
            Ok(serde_json::to_value(vec![remote("a"), remote("b")]).unwrap()),
        );
    }),
    ("Jobs", |a| {
        a.switch_view(View::Download);
        a.focus[View::Download.index()] = Pane::Jobs;
    }),
    ("Eq", |a| a.switch_view(View::Eq)),
    ("Eq/Profiles", |a| {
        a.switch_view(View::Eq);
        a.focus[View::Eq.index()] = Pane::EqProfiles;
    }),
    ("Eq/Profiles/Filter", |a| {
        a.switch_view(View::Eq);
        a.focus[View::Eq.index()] = Pane::EqProfiles;
        a.on_key(key(KeyCode::Char('/')));
    }),
    ("Eq/Editor", |a| {
        a.switch_view(View::Eq);
        a.focus[View::Eq.index()] = Pane::EqEditor;
    }),
    ("Eq/Prompt", |a| {
        a.switch_view(View::Eq);
        a.focus[View::Eq.index()] = Pane::EqEditor;
        a.on_key(key(KeyCode::Char('T')));
    }),
    ("Logs", |a| a.switch_view(View::Logs)),
    ("Settings", |a| a.switch_view(View::Settings)),
    ("Settings/Doc", |a| {
        a.switch_view(View::Settings);
        a.on_key(key(KeyCode::Char('?')));
    }),
    ("Settings/Edit", |a| {
        a.switch_view(View::Settings);
        a.on_list(ListId::Settings, ListOp::Activate(1));
    }),
    ("Song", open_song),
    ("Song/Form", |a| {
        open_song(a);
        a.on_key(key(KeyCode::Char('E')));
    }),
    ("Song/Prompt", |a| {
        open_song(a);
        a.on_key(key(KeyCode::Char('t')));
    }),
    ("Song/ResetConfirm", |a| {
        open_song(a);
        a.on_key(key(KeyCode::Char('X')));
    }),
    ("Song over Library", |a| {
        a.switch_view(View::Library);
        open_song(a);
    }),
    ("Output", |a| {
        a.on_key(key(KeyCode::Char('o')));
    }),
    ("Help", |a| a.help = true),
    ("Quit/Asking", |a| {
        a.on_key(key(KeyCode::Char('q')));
    }),
    ("Quit/Stopping", |a| {
        a.on_key(key(KeyCode::Char('q')));
        a.on_key(key(KeyCode::Char('y')));
    }),
    ("Delete", |a| {
        a.delete_prompt = Some(DeletePrompt::Songs(vec![1]))
    }),
];

fn open_song(a: &mut App) {
    a.open_song(1);
    a.song.set_detail(detail(1));
}

fn keys() -> Vec<(&'static str, KeyEvent)> {
    vec![
        ("x", key(KeyCode::Char('x'))),
        ("a", key(KeyCode::Char('a'))),
        ("y", key(KeyCode::Char('y'))),
        ("n", key(KeyCode::Char('n'))),
        ("q", key(KeyCode::Char('q'))),
        ("?", key(KeyCode::Char('?'))),
        ("o", key(KeyCode::Char('o'))),
        ("E", key(KeyCode::Char('E'))),
        ("/", key(KeyCode::Char('/'))),
        ("space", key(KeyCode::Char(' '))),
        ("Esc", key(KeyCode::Esc)),
        ("Enter", key(KeyCode::Enter)),
        ("Tab", key(KeyCode::Tab)),
        (
            "S-Tab",
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        ),
        ("Left", key(KeyCode::Left)),
        ("Right", key(KeyCode::Right)),
        ("Down", key(KeyCode::Down)),
        ("A-1", alt(KeyCode::Char('1'))),
        ("A-Right", alt(KeyCode::Right)),
        ("C-c", ctrl('c')),
    ]
}

/// The focused pane's list, if it has one.
fn list(app: &App) -> Option<&ListPane> {
    match app.pane() {
        Pane::Queue => Some(&app.queue_view.pane),
        Pane::Library => Some(&app.library.pane),
        Pane::Playlists => Some(&app.playlists.pane),
        Pane::Search => Some(&app.search.pane),
        Pane::Jobs => Some(&app.downloads.pane),
        Pane::Logs => Some(&app.logs.pane),
        Pane::EqProfiles => Some(&app.eq.view.profiles),
        Pane::Lyrics
        | Pane::Settings
        | Pane::EqEditor
        | Pane::RecSessions
        | Pane::RecWave
        | Pane::RecSegments
        | Pane::RecMeta => None,
    }
}

/// Everything a key can change that matters for routing.
fn snapshot(app: &App) -> Vec<(&'static str, String)> {
    let song = &app.song;
    let status = app.store.status.as_ref();
    vec![
        ("view", format!("{:?}", app.view)),
        ("pane", format!("{:?}", app.pane())),
        ("modals", format!("{:?}", app.modals.as_slice())),
        ("help", app.help.to_string()),
        ("quit_prompt", format!("{:?}", app.quit.prompt())),
        ("quit", app.quit.exiting().to_string()),
        ("delete_prompt", format!("{:?}", app.delete_prompt)),
        ("context", app.hint_context().to_string()),
        (
            "list",
            list(app).map_or("-".into(), |l| {
                format!(
                    "filter={} query={:?} item={:?} marked={:?}",
                    l.on_filter(),
                    l.query(),
                    l.selected_item(),
                    l.marked()
                )
            }),
        ),
        (
            "song",
            format!(
                "form={} prompt={:?} reset={} tag={} scroll={}",
                song.form.is_some(),
                song.prompt.as_ref().map(|p| p.text.as_str()),
                song.confirm_reset,
                song.selected_tag,
                song.scroll
            ),
        ),
        (
            "settings_edit",
            (app.settings_view.child() == Some(LayerId::SettingsEdit)).to_string(),
        ),
        ("settings_doc", app.settings_view.doc_open().to_string()),
        ("settings", format!("{:?}", app.settings)),
        ("output_cursor", app.output.cursor.to_string()),
        ("lyrics_scroll", app.lyrics_pane.scroll.to_string()),
        (
            "player",
            status.map_or("-".into(), |s| {
                format!("vol={} pos={}", s.volume, s.position_ms)
            }),
        ),
        ("flash", format!("{:?}", app.flash.map(|(b, _)| b))),
        (
            "notice",
            format!("{:?}", app.notice.as_ref().map(|n| &n.text)),
        ),
        (
            "edit_lyrics",
            (app.pending_edit == Some(PendingEdit::Lyrics)).to_string(),
        ),
    ]
}

fn drain(rx: &mut Requests) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .map(|(m, tag)| format!("{tag:?} {m:?}"))
        .collect()
}

#[tokio::test]
async fn routing_matrix() {
    let mut out = String::new();
    for (name, setup) in TARGETS {
        out.push_str(&format!("## {name}\n"));
        for (label, k) in keys() {
            let (mut app, mut rx) = base();
            setup(&mut app);
            drain(&mut rx);
            let before = snapshot(&app);
            let redraw = app.on_key(k);
            let after = snapshot(&app);
            let changes: Vec<String> = before
                .iter()
                .zip(&after)
                .filter(|(b, a)| b.1 != a.1)
                .map(|(b, a)| format!("{}: {} -> {}", b.0, b.1, a.1))
                .collect();
            let requests = drain(&mut rx);
            out.push_str(&format!("{label:8} redraw={redraw}"));
            if changes.is_empty() && requests.is_empty() {
                out.push_str(" (nothing)");
            }
            out.push('\n');
            for c in changes {
                out.push_str(&format!("    {c}\n"));
            }
            for r in requests {
                out.push_str(&format!("    request {r}\n"));
            }
        }
        out.push('\n');
    }
    golden("routing_matrix", &out);
}

/// The key bar row, and under it `^` where a cell is a highlighted key token.
fn bar(app: &App, w: u16) -> String {
    let buf = render(app, w, 30);
    let y = buf.area.height - 1;
    let text = rows(&buf).pop().unwrap();
    let mask: String = (0..w)
        .map(|x| {
            if buf[(x, y)].bg == ratatui::style::Color::Cyan {
                '^'
            } else {
                ' '
            }
        })
        .collect();
    format!("{}\n{}\n", text.trim_end(), mask.trim_end())
}

#[tokio::test]
async fn key_bar_in_every_context() {
    let mut out = String::new();
    for (name, setup) in TARGETS {
        let (mut app, _rx) = base();
        setup(&mut app);
        out.push_str(&format!("## {name} ({})\n", app.hint_context()));
        out.push_str(&bar(&app, 200));
        out.push_str(&bar(&app, 60));
        out.push('\n');
    }
    golden("key_bar", &out);
}

#[tokio::test]
async fn help_overlay() {
    let (mut app, _rx) = base();
    app.help = true;
    let mut out = String::new();
    for (w, h) in [(140, 50), (70, 100)] {
        out.push_str(&format!("## {w}x{h}\n"));
        for r in rows(&render(&app, w, h)) {
            out.push_str(r.trim_end());
            out.push('\n');
        }
        out.push('\n');
    }
    golden("help", &out);
}

#[tokio::test]
async fn path_per_target() {
    let mut out = String::new();
    for (name, setup) in TARGETS {
        let (mut app, _rx) = base();
        setup(&mut app);
        out.push_str(&format!("{name:20} {:?}\n", app.path().0));
    }
    golden("paths", &out);
}
