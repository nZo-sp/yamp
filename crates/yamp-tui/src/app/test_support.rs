//! Helpers shared by the `App` test modules.
use super::*;

pub(super) fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// An app that believes it is connected to a daemon it started (pid 7). The client
/// points nowhere, so every request gets an `unavailable` reply.
pub(super) fn owning_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
    let (client, rx) = Client::spawn("ws://127.0.0.1:1/ws".into());
    let mut app = App::new(client, Some(7));
    app.store.conn = Conn::Connected;
    app.quit.set_owns_daemon(true);
    (app, rx)
}

pub(super) fn alt(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::ALT)
}

pub(super) fn song(id: i64) -> yamp_proto::Song {
    yamp_proto::Song {
        id,
        path: format!("{id}.mp3"),
        title: format!("song {id}"),
        artist: None,
        album: None,
        duration_ms: None,
        year: None,
        genre: None,
        missing: false,
        play_count: 0,
        last_played: None,
        tags: vec!["live".into()],
    }
}

pub(super) fn detail(id: i64) -> yamp_proto::SongDetail {
    yamp_proto::SongDetail {
        song: song(id),
        lyrics: None,
    }
}

pub(super) fn render(app: &App, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    t.draw(|f| views::draw(f, app)).unwrap();
    t.backend().buffer().clone()
}

pub(super) fn rows(buf: &ratatui::buffer::Buffer) -> Vec<String> {
    let a = buf.area;
    (0..a.height)
        .map(|y| (0..a.width).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

pub(super) fn playing_status(
    state: yamp_proto::PlaybackState,
    loop_on: bool,
) -> yamp_proto::Status {
    yamp_proto::Status {
        state,
        current: Some(0),
        song: Some(song(1)),
        position_ms: 0,
        duration_ms: Some(10_000),
        volume: 65,
        loop_on,
    }
}

pub(super) fn click(x: u16, y: u16) -> TermEvent {
    TermEvent::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })
}

/// Column of the first `needle` in `row`.
pub(super) fn col(row: &str, needle: &str) -> u16 {
    let byte = row
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} in {row}"));
    ratatui::text::Span::raw(&row[..byte]).width() as u16
}

pub(super) fn wheel(down: bool, x: u16, y: u16) -> TermEvent {
    use crossterm::event::MouseEventKind as K;
    TermEvent::Mouse(crossterm::event::MouseEvent {
        kind: if down { K::ScrollDown } else { K::ScrollUp },
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })
}

pub(super) fn remote(id: &str) -> yamp_proto::RemoteTrack {
    yamp_proto::RemoteTrack {
        id: id.into(),
        title: id.into(),
        uploader: None,
        duration_ms: None,
        url: None,
    }
}

pub(super) fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

pub(super) fn sent(rx: &mut UnboundedReceiver<(Method, Tag)>) -> Vec<Method> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .map(|(m, _)| m)
        .collect()
}

pub(super) fn lyrics_detail(id: i64, text: &str, format: yamp_proto::LyricsFormat) -> Reply {
    lyrics_detail_sync(id, text, format, false)
}

pub(super) fn lyrics_detail_sync(
    id: i64,
    text: &str,
    format: yamp_proto::LyricsFormat,
    needs_sync: bool,
) -> Reply {
    let mut d = detail(id);
    d.lyrics = Some(yamp_proto::Lyrics {
        text: text.into(),
        format,
        source: yamp_proto::LyricsSource::Lrclib,
        needs_sync,
    });
    Ok(serde_json::to_value(d).unwrap())
}

pub(super) fn row_with<'a>(rows: &'a [String], needle: &str) -> Option<(usize, &'a String)> {
    rows.iter().enumerate().find(|(_, r)| r.contains(needle))
}

pub(super) fn daemon_settings(lyrics: bool) -> yamp_proto::Settings {
    yamp_proto::Settings {
        library_path: "/music".into(),
        downloads_subdir: "downloads".into(),
        volume: 80,
        lyrics_auto_fetch: lyrics,
        bind: "127.0.0.1".into(),
        port: 7700,
        output_device: None,
        agent_instruction: String::new(),
        reserve_db: 6.0,
        providers: vec![],
        providers_started: vec![],
        providers_editable: true,
        providers_restart: false,
    }
}

pub(super) fn playlist(id: i64, name: &str) -> yamp_proto::PlaylistInfo {
    yamp_proto::PlaylistInfo {
        id,
        name: name.into(),
        songs: 2,
        duration_ms: 125_000,
        updated_ms: 0,
    }
}
