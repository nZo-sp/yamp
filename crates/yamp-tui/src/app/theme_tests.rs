//! `App` tests: themes (spec 049): the filled style keeps every layout of the classic one.
use super::test_support::*;
use super::*;
use crate::theme::{Palette, UiStyle};
use ratatui::style::Color;

/// An app on every view in turn, with a playing song, a queue, a library page and a toast.
fn busy_app() -> (App, UnboundedReceiver<ClientMsg<Tag>>) {
    use yamp_proto::PlaybackState as S;
    let (mut app, rx) = owning_app();
    app.store.status = Some(playing_status(S::Playing, false));
    app.store.position_at = Some(app.started);
    app.now = app.started;
    app.store.queue = yamp_proto::Queue {
        playlist: None,
        current: Some(0),
        songs: vec![song(1), song(2)],
    };
    app.queue_view.sync(&app.store.queue);
    app.library.set_songs(vec![song(7), song(8)]);
    app.error("something failed".into());
    (app, rx)
}

fn filled(p: &'static Palette) -> Theme {
    Theme {
        style: UiStyle::Filled,
        palette: p,
    }
}

#[tokio::test]
async fn filled_keeps_every_hit_area_of_classic() {
    let (mut app, _rx) = busy_app();
    for view in View::ALL.iter().copied() {
        app.switch_view(view);
        for (w, h) in [(120, 40), (80, 24), (60, 16)] {
            app.theme = Theme::default();
            render(&app, w, h);
            let classic = app.hits.snapshot();
            assert!(!classic.is_empty());
            for p in Palette::ALL {
                app.theme = filled(p);
                render(&app, w, h);
                assert_eq!(app.hits.snapshot(), classic, "{view:?} {w}x{h} {}", p.name);
            }
        }
    }
}

#[tokio::test]
async fn filled_leaves_no_cell_without_a_background() {
    let (mut app, _rx) = busy_app();
    for view in View::ALL.iter().copied() {
        app.switch_view(view);
        for p in Palette::ALL {
            app.theme = filled(p);
            let buf = render(&app, 100, 30);
            for y in 0..30 {
                for x in 0..100 {
                    assert_ne!(
                        buf[(x, y)].bg,
                        Color::Reset,
                        "{view:?} {} ({x}, {y}): {:#?}",
                        p.name,
                        rows(&buf)
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn filled_focused_pane_has_an_accent_strip_and_edges() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    app.switch_view(View::Library);
    assert_eq!(app.pane(), Pane::Library);
    let p = &crate::theme::GRAPHITE;
    app.theme = filled(p);
    let buf = render(&app, 120, 20);
    let r = rows(&buf);
    // Row 4: the two title strips, side by side.
    let lib = col(&r[4], "Library (2)");
    let queue = col(&r[4], "Queue (2)");
    let accent = p.accent.fg.unwrap();
    let strip = p.strip.bg.unwrap();
    let surface = p.surface.bg.unwrap();
    let base = p.base.bg.unwrap();
    // Focused: accent strip, on-accent bold title, accent edges.
    assert_eq!(buf[(lib, 4)].bg, accent);
    assert_eq!(buf[(lib, 4)].fg, p.on_accent.fg.unwrap());
    assert!(
        buf[(lib, 4)]
            .modifier
            .contains(ratatui::style::Modifier::BOLD)
    );
    assert_eq!((buf[(0, 4)].symbol(), buf[(0, 4)].fg), ("▐", accent));
    assert_eq!((buf[(0, 5)].symbol(), buf[(0, 5)].fg), ("▐", accent));
    assert_eq!(buf[(0, 5)].bg, base, "outer half on the base");
    assert_eq!((buf[(0, 18)].symbol(), buf[(1, 18)].symbol()), ("▝", "▀"));
    // Unfocused: strip background, dim title, edges in the panel colour.
    assert_eq!(buf[(queue, 4)].bg, strip);
    assert_eq!(buf[(queue, 4)].fg, p.dim.fg.unwrap());
    assert_eq!((buf[(119, 5)].symbol(), buf[(119, 5)].fg), ("▌", surface));
    // The inside is the panel surface.
    assert_eq!(buf[(1, 5)].bg, surface);
    // `Tab` swaps them.
    app.on_key(key(KeyCode::Tab));
    let buf = render(&app, 120, 20);
    assert_eq!(buf[(lib, 4)].bg, strip);
    assert_eq!(buf[(queue, 4)].bg, accent);
}

#[tokio::test]
async fn filled_nav_has_chips_and_the_connection_on_the_right() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    let p = &crate::theme::AMBER;
    app.theme = filled(p);
    app.store.conn = crate::state::Conn::Connecting;
    let buf = render(&app, 120, 20);
    let r = rows(&buf);
    assert!(r[0].starts_with("▗▄▄") && r[0].ends_with("▄▖"), "{}", r[0]);
    assert!(
        r[1].trim_end_matches('▌')
            .trim_end()
            .ends_with("connecting…  yamp"),
        "{}",
        r[1]
    );
    let current = col(&r[1], app.view.title());
    assert_eq!(buf[(current, 1)].bg, p.accent.fg.unwrap());
    let other = View::ALL.iter().find(|v| **v != app.view).unwrap();
    assert_eq!(
        buf[(col(&r[1], other.title()), 1)].bg,
        p.surface_alt.bg.unwrap()
    );
    let yamp = col(&r[1], "yamp");
    assert_eq!(buf[(yamp, 1)].fg, p.warning.fg.unwrap());
}

#[tokio::test]
async fn filled_floating_box_has_an_accent_strip_over_the_backdrop() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    let p = &crate::theme::GRAPHITE;
    app.theme = filled(p);
    app.help = true;
    let buf = render(&app, 100, 30);
    let r = rows(&buf);
    let (y, row) = row_with(&r, "Keys (any key closes)").unwrap();
    let x = col(row, "Keys");
    assert_eq!(buf[(x, y as u16)].bg, p.accent.fg.unwrap());
    // Around the box: the backdrop.
    assert_eq!(buf[(0, 0)].bg, p.backdrop.bg.unwrap());
}

#[tokio::test]
async fn filled_box_has_a_screen_window_and_half_block_keys() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    app.switch_view(View::NowPlaying);
    let p = &crate::theme::AMBER;
    app.theme = filled(p);
    let buf = render(&app, 80, 24);
    let r = rows(&buf);
    // Box rows 3-13: the display window (rows 4-8) has no border, only the screen.
    let screen = p.screen.bg.unwrap();
    assert_eq!((buf[(1, 4)].symbol(), buf[(1, 4)].bg), (" ", screen));
    let title = col(&r[5], "song 1");
    assert_eq!(buf[(title, 5)].bg, screen);
    assert_eq!(buf[(title, 5)].fg, p.display.fg.unwrap());
    // Played progress in `active`, the rest `disabled`.
    let knob = col(&r[8], "●");
    assert_eq!(buf[(knob, 8)].fg, p.active.fg.unwrap());
    assert_eq!(buf[(knob + 1, 8)].fg, p.disabled.fg.unwrap());
    // Keys: half-block edges over the panel; ▶ is pressed (active face, shadow on top).
    let play = col(&r[11], "▶");
    assert_eq!(buf[(play, 11)].bg, p.active.fg.unwrap());
    assert_eq!(buf[(play, 10)].symbol(), "▄");
    assert_eq!(buf[(play, 10)].fg, p.key_shadow.fg.unwrap());
    assert_eq!(buf[(play, 10)].bg, p.surface.bg.unwrap());
    let next = col(&r[11], "⏭");
    assert_eq!(buf[(next, 11)].bg, p.key_face.bg.unwrap());
    assert_eq!(buf[(next, 10)].fg, p.key_edge.fg.unwrap());
    assert_eq!(buf[(next, 12)].symbol(), "▀");
}

#[tokio::test]
async fn filled_spectrum_sits_on_the_screen_with_a_floor() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    app.switch_view(View::NowPlaying);
    app.settings
        .toggle(crate::views::now_playing::NowPane::Spectrum);
    app.store.spectrum.push(&[0; 64], None, app.now);
    let p = &crate::theme::GRAPHITE;
    app.theme = filled(p);
    let buf = render(&app, 100, 40);
    let r = rows(&buf);
    let (sy, _) = row_with(&r, " Spectrum ").unwrap();
    // First bar row: silence lights only the bottom dots, so it is all floor on the screen.
    let (x, y) = (2, sy as u16 + 1);
    assert_eq!(buf[(x, y)].symbol(), "⣀");
    assert_eq!(buf[(x, y)].fg, p.disabled.fg.unwrap());
    assert_eq!(buf[(x, y)].bg, p.screen.bg.unwrap());
    // The labels row (under the bars) is dim on the panel.
    let (ly, lrow) = row_with(&r, "1k").unwrap();
    let lx = col(lrow, "1k");
    assert_eq!(buf[(lx, ly as u16)].fg, p.dim.fg.unwrap());
    assert_eq!(buf[(lx, ly as u16)].bg, p.surface.bg.unwrap());
}

#[tokio::test]
async fn queue_and_lyrics_use_the_palette_roles() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    app.switch_view(View::NowPlaying);
    app.store.queue.songs[1].missing = true;
    for theme in [Theme::default(), filled(&crate::theme::LIGHT)] {
        let p = theme.palette;
        app.theme = theme;
        let buf = render(&app, 100, 40);
        let r = rows(&buf);
        // Queue: the playing entry `active` bold, a missing one `error`.
        let (y, row) = row_with(&r, "▶").unwrap();
        let x = col(row, "▶");
        assert_eq!(buf[(x, y as u16)].fg, p.active.fg.unwrap());
        let (y, row) = row_with(&r, "(missing)").unwrap();
        assert_eq!(
            buf[(col(row, "(missing)"), y as u16)].fg,
            p.error.fg.unwrap()
        );
        // No lyrics: the note in `dim`.
        let (y, row) = row_with(&r, "no lyrics").unwrap();
        let cell = &buf[(col(row, "no lyrics"), y as u16)];
        assert_eq!(cell.fg, p.dim.fg.unwrap_or(ratatui::style::Color::Reset));
        assert_eq!(cell.modifier, p.dim.add_modifier);
    }
}

#[tokio::test]
async fn eq_view_uses_the_palette_roles() {
    let (mut app, _rx) = busy_app();
    app.notice = None;
    let mut eq = yamp_proto::EqState::default();
    let mut curve = yamp_proto::EqCurve::default();
    curve.bands[0].gain_db = 12.0;
    curve.bands[1].gain_db = -12.0;
    eq.profiles.push(yamp_proto::EqProfile {
        target: yamp_proto::EqTarget::Tag {
            tag: "dance".into(),
        },
        curve,
        song: None,
    });
    eq.active = yamp_proto::EqTarget::Tag {
        tag: "dance".into(),
    };
    app.store.apply(Event::EqChanged(Box::new(eq)));
    app.switch_view(View::Eq);
    app.sync_views();
    for theme in [Theme::default(), filled(&crate::theme::AMBER)] {
        let p = theme.palette;
        app.theme = theme;
        let buf = render(&app, 100, 30);
        let r = rows(&buf);
        let fg = |s: ratatui::style::Style| s.fg.unwrap_or(Color::Reset);
        // Profile marks `active` (classic: the filled cursor row takes its own colours).
        let (y, row) = row_with(&r, "▶✓ #dance").unwrap();
        if !theme.is_filled() {
            assert_eq!(buf[(col(row, "▶✓"), y as u16)].fg, fg(p.active));
        }
        // The dB scale `display_dim`, on the screen when filled.
        let (y, row) = row_with(&r, "+12").unwrap();
        let cell = &buf[(col(row, "+12"), y as u16)];
        assert_eq!(
            (cell.fg, cell.modifier),
            (fg(p.display_dim), p.display_dim.add_modifier)
        );
        let screen = theme
            .surface(crate::theme::Surface::Screen)
            .bg
            .unwrap_or(Color::Reset);
        assert_eq!(cell.bg, screen);
        // Band 1 (a boost) shows a `level_low` bar, band 2 (a cut) a `cut` bar.
        let bars = |style: ratatui::style::Style| {
            buf.content()
                .iter()
                .filter(|c| c.symbol() == "┃" && c.fg == fg(style))
                .count()
        };
        assert!(bars(p.level_low) > 0 && bars(p.cut) > 0);
        // The response curve `curve`.
        assert!(buf.content().iter().any(|c| c.fg == fg(p.curve)
            && ('\u{2801}'..='\u{28ff}').contains(&c.symbol().chars().next().unwrap())));
    }
}
