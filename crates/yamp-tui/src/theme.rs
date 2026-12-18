//! TUI themes (spec 049): a drawing [`UiStyle`] (classic borders or filled surfaces) and
//! a [`Palette`] mapping every semantic colour role to a [`Style`]. Views ask the
//! [`Theme`] for a role instead of naming a colour.

use ratatui::style::{Color, Modifier, Style};

/// How panes and chrome are drawn (spec 049 D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiStyle {
    /// Line borders on the terminal's background (the original look).
    #[default]
    Classic,
    /// Solid surfaces, half-cell edges, no line borders.
    Filled,
}

impl UiStyle {
    pub const ALL: [UiStyle; 2] = [UiStyle::Classic, UiStyle::Filled];
    pub const NAMES: [&'static str; 2] = ["classic", "filled"];

    /// The name stored in `tui.toml`.
    pub fn name(self) -> &'static str {
        match self {
            UiStyle::Classic => "classic",
            UiStyle::Filled => "filled",
        }
    }

    pub fn named(name: &str) -> Option<UiStyle> {
        UiStyle::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// The cassette deck's fixed colours (spec 049 D4 `deck_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deck {
    pub frame: Color,
    pub print: Color,
    pub glass: Color,
    pub glass_edge: Color,
    pub counter: Color,
    pub tape: Color,
    pub pack_edge: Color,
    pub hub: Color,
    pub spoke: Color,
    pub stripe_top: Color,
    pub stripe_bottom: Color,
    pub dim: Color,
}

/// The cassette's colours, shared by every palette (they already are amber/grey).
const DECK: Deck = Deck {
    frame: Color::Indexed(245),
    print: Color::Indexed(242),
    glass: Color::Indexed(235),
    glass_edge: Color::Indexed(240),
    counter: Color::Indexed(233),
    tape: Color::Indexed(94),
    pack_edge: Color::Indexed(130),
    hub: Color::Indexed(252),
    spoke: Color::Indexed(255),
    stripe_top: Color::Indexed(208),
    stripe_bottom: Color::Indexed(166),
    dim: Color::Indexed(240),
};

/// One `Style` per semantic role (spec 049 D4). A role may be a modifier (`DIM`,
/// `REVERSED`) rather than a colour: that is how `terminal` reproduces the classic look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub name: &'static str,
    // Surfaces: filled style only (see `Theme::surface`).
    pub base: Style,
    pub surface: Style,
    pub surface_alt: Style,
    pub strip: Style,
    pub screen: Style,
    // Text.
    pub text: Style,
    pub dim: Style,
    pub disabled: Style,
    // Interaction.
    pub accent: Style,
    pub on_accent: Style,
    pub cursor: Style,
    pub cursor_inactive: Style,
    pub highlight: Style,
    pub active: Style,
    // Status.
    pub success: Style,
    pub warning: Style,
    pub error: Style,
    pub record: Style,
    // Levels.
    pub level_low: Style,
    pub level_mid: Style,
    pub level_high: Style,
    pub peak: Style,
    // Data.
    pub segment: [Style; 2],
    pub curve: Style,
    // Devices.
    pub key_face: Style,
    pub key_edge: Style,
    pub key_shadow: Style,
    pub display: Style,
    pub display_dim: Style,
    pub deck: Deck,
    // Overlay.
    pub backdrop: Style,
}

const fn fg(c: Color) -> Style {
    Style::new().fg(c)
}

const fn bg(c: Color) -> Style {
    Style::new().bg(c)
}

const fn ix(n: u8) -> Color {
    Color::Indexed(n)
}

/// ANSI colours and modifiers: follows the terminal's theme. Classic + `terminal` is the
/// original look.
pub const TERMINAL: Palette = Palette {
    name: "terminal",
    base: bg(Color::Black),
    surface: bg(Color::Black),
    surface_alt: bg(Color::Black),
    strip: bg(Color::DarkGray),
    screen: bg(Color::Black),
    text: Style::new(),
    dim: Style::new().add_modifier(Modifier::DIM),
    disabled: fg(Color::DarkGray),
    accent: fg(Color::Cyan),
    on_accent: fg(Color::Black),
    cursor: Style::new().add_modifier(Modifier::REVERSED),
    cursor_inactive: Style::new().add_modifier(Modifier::REVERSED),
    highlight: fg(Color::Yellow),
    active: fg(Color::Green),
    success: fg(Color::Green),
    warning: fg(Color::Yellow),
    error: fg(Color::Red),
    record: fg(Color::Red),
    level_low: fg(Color::Green),
    level_mid: fg(Color::Yellow),
    level_high: fg(Color::Red),
    peak: fg(Color::White),
    segment: [fg(Color::Cyan), fg(Color::Blue)],
    curve: fg(Color::LightCyan),
    key_face: fg(Color::Black).bg(Color::Gray),
    key_edge: fg(Color::Gray),
    key_shadow: fg(Color::DarkGray),
    display: Style::new(),
    display_dim: Style::new().add_modifier(Modifier::DIM),
    deck: DECK,
    backdrop: fg(ix(242)).bg(ix(234)),
};

/// Dark greys, cyan accent, teal display.
pub const GRAPHITE: Palette = Palette {
    name: "graphite",
    base: bg(ix(234)),
    surface: bg(ix(236)),
    surface_alt: bg(ix(237)),
    strip: bg(ix(239)),
    screen: bg(ix(233)),
    text: fg(ix(252)),
    dim: fg(ix(245)),
    disabled: fg(ix(239)),
    accent: fg(ix(44)),
    on_accent: fg(ix(16)),
    cursor: fg(ix(16)).bg(ix(44)),
    cursor_inactive: fg(ix(252)).bg(ix(239)),
    highlight: fg(ix(221)),
    active: fg(ix(71)),
    success: fg(ix(71)),
    warning: fg(ix(178)),
    error: fg(ix(167)),
    record: fg(ix(167)),
    level_low: fg(ix(71)),
    level_mid: fg(ix(178)),
    level_high: fg(ix(167)),
    peak: fg(ix(255)),
    segment: [fg(ix(44)), fg(ix(33))],
    curve: fg(ix(87)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    display: fg(ix(87)),
    display_dim: fg(ix(37)),
    deck: DECK,
    backdrop: fg(ix(242)).bg(ix(233)),
};

/// Near-black, orange accent, amber display (matches the cassette).
pub const AMBER: Palette = Palette {
    name: "amber",
    base: bg(ix(233)),
    surface: bg(ix(235)),
    surface_alt: bg(ix(236)),
    strip: bg(ix(238)),
    screen: bg(ix(232)),
    text: fg(ix(252)),
    dim: fg(ix(244)),
    disabled: fg(ix(238)),
    accent: fg(ix(208)),
    on_accent: fg(ix(16)),
    cursor: fg(ix(16)).bg(ix(208)),
    cursor_inactive: fg(ix(252)).bg(ix(238)),
    highlight: fg(ix(227)),
    active: fg(ix(71)),
    success: fg(ix(71)),
    warning: fg(ix(178)),
    error: fg(ix(167)),
    record: fg(ix(167)),
    level_low: fg(ix(71)),
    level_mid: fg(ix(178)),
    level_high: fg(ix(167)),
    peak: fg(ix(255)),
    segment: [fg(ix(208)), fg(ix(172))],
    curve: fg(ix(214)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    display: fg(ix(214)),
    display_dim: fg(ix(130)),
    deck: DECK,
    backdrop: fg(ix(241)).bg(ix(232)),
};

/// Light greys, blue accent, dark text.
pub const LIGHT: Palette = Palette {
    name: "light",
    base: bg(ix(248)),
    surface: bg(ix(254)),
    surface_alt: bg(ix(253)),
    strip: bg(ix(250)),
    screen: bg(ix(236)),
    text: fg(ix(235)),
    dim: fg(ix(242)),
    disabled: fg(ix(247)),
    accent: fg(ix(25)),
    on_accent: fg(ix(231)),
    cursor: fg(ix(231)).bg(ix(25)),
    cursor_inactive: fg(ix(235)).bg(ix(250)),
    highlight: fg(ix(130)),
    active: fg(ix(28)),
    success: fg(ix(28)),
    warning: fg(ix(136)),
    error: fg(ix(160)),
    record: fg(ix(160)),
    level_low: fg(ix(71)),
    level_mid: fg(ix(178)),
    level_high: fg(ix(167)),
    peak: fg(ix(255)),
    segment: [fg(ix(39)), fg(ix(75))],
    curve: fg(ix(81)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    display: fg(ix(22)),
    display_dim: fg(ix(65)),
    deck: DECK,
    backdrop: fg(ix(245)).bg(ix(251)),
};

impl Palette {
    /// The built-ins, in picker order.
    pub const ALL: [&'static Palette; 4] = [&TERMINAL, &GRAPHITE, &AMBER, &LIGHT];
    pub const NAMES: [&'static str; 4] = ["terminal", "graphite", "amber", "light"];

    pub fn named(name: &str) -> Option<&'static Palette> {
        Palette::ALL.into_iter().find(|p| p.name == name)
    }
}

/// A surface role (spec 049 D6: painted only in the filled style).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Base,
    Panel,
    PanelAlt,
    Strip,
    Screen,
}

/// The active style and palette. `Copy`: views take it by value from the `App`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub style: UiStyle,
    pub palette: &'static Palette,
}

impl Default for Theme {
    /// Classic + `terminal`: the original look.
    fn default() -> Self {
        Theme {
            style: UiStyle::Classic,
            palette: &TERMINAL,
        }
    }
}

impl Theme {
    /// The style of a surface: empty in the classic style, which keeps the terminal's
    /// background (D6).
    pub fn surface(&self, s: Surface) -> Style {
        if self.style == UiStyle::Classic {
            return Style::new();
        }
        let p = self.palette;
        match s {
            Surface::Base => p.base,
            Surface::Panel => p.surface,
            Surface::PanelAlt => p.surface_alt,
            Surface::Strip => p.strip,
            Surface::Screen => p.screen,
        }
    }

    /// Normal text: the terminal's default in the classic style (D6).
    pub fn text(&self) -> Style {
        match self.style {
            UiStyle::Classic => Style::new(),
            UiStyle::Filled => self.palette.text,
        }
    }

    /// Text on an accent fill (key bar keys, popup hints, focused strips): `on_accent`
    /// over the accent colour.
    pub fn accent_fill(&self) -> Style {
        let p = self.palette;
        match p.accent.fg {
            Some(c) => p.on_accent.bg(c),
            None => p.on_accent,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_roles_are_the_classic_styles() {
        let p = &TERMINAL;
        assert_eq!(p.accent, Style::new().fg(Color::Cyan));
        assert_eq!(p.accent.bold(), Style::new().fg(Color::Cyan).bold());
        assert_eq!(p.cursor, Style::new().reversed());
        assert_eq!(p.cursor_inactive, Style::new().reversed());
        assert_eq!(p.dim, Style::new().dim());
        assert_eq!(p.disabled, Style::new().fg(Color::DarkGray));
        assert_eq!(p.highlight, Style::new().fg(Color::Yellow));
        assert_eq!(p.active, Style::new().fg(Color::Green));
        assert_eq!(p.success, Style::new().fg(Color::Green));
        assert_eq!(p.warning, Style::new().fg(Color::Yellow));
        assert_eq!(p.error, Style::new().fg(Color::Red));
        assert_eq!(p.record, Style::new().fg(Color::Red));
        assert_eq!(
            [p.level_low, p.level_mid, p.level_high, p.peak],
            [Color::Green, Color::Yellow, Color::Red, Color::White].map(|c| Style::new().fg(c))
        );
        assert_eq!(
            p.segment,
            [Color::Cyan, Color::Blue].map(|c| Style::new().fg(c))
        );
        assert_eq!(p.curve, Style::new().fg(Color::LightCyan));
        assert_eq!(p.key_face, Style::new().fg(Color::Black).bg(Color::Gray));
        assert_eq!(
            p.backdrop,
            Style::new().fg(Color::Indexed(242)).bg(Color::Indexed(234))
        );
        // Key bar keys: black on cyan.
        assert_eq!(
            Theme::default().accent_fill(),
            Style::new().fg(Color::Black).bg(Color::Cyan)
        );
    }

    #[test]
    fn classic_paints_no_surface_and_default_text() {
        for p in Palette::ALL {
            let classic = Theme {
                style: UiStyle::Classic,
                palette: p,
            };
            let filled = Theme {
                style: UiStyle::Filled,
                palette: p,
            };
            for s in [
                Surface::Base,
                Surface::Panel,
                Surface::PanelAlt,
                Surface::Strip,
                Surface::Screen,
            ] {
                assert_eq!(classic.surface(s), Style::new());
                assert!(filled.surface(s).bg.is_some(), "{} {s:?}", p.name);
            }
            assert_eq!(classic.text(), Style::new());
            assert_eq!(filled.text(), p.text);
        }
    }

    #[test]
    fn names_round_trip() {
        for (p, name) in Palette::ALL.into_iter().zip(Palette::NAMES) {
            assert_eq!(p.name, name);
            assert_eq!(Palette::named(name), Some(p));
        }
        for (s, name) in UiStyle::ALL.into_iter().zip(UiStyle::NAMES) {
            assert_eq!(s.name(), name);
            assert_eq!(UiStyle::named(name), Some(s));
        }
        assert_eq!(Palette::named("neon"), None);
        assert_eq!(UiStyle::named("Filled"), None);
        assert_eq!(Theme::default().style, UiStyle::Classic);
        assert_eq!(Theme::default().palette.name, "terminal");
    }

    #[test]
    fn non_terminal_palettes_use_only_indexed_colours() {
        let indexed = |s: Style| {
            [s.fg, s.bg]
                .into_iter()
                .flatten()
                .all(|c| matches!(c, Color::Indexed(_)))
        };
        for p in [&GRAPHITE, &AMBER, &LIGHT] {
            let roles = [
                p.base,
                p.surface,
                p.surface_alt,
                p.strip,
                p.screen,
                p.text,
                p.dim,
                p.disabled,
                p.accent,
                p.on_accent,
                p.cursor,
                p.cursor_inactive,
                p.highlight,
                p.active,
                p.success,
                p.warning,
                p.error,
                p.record,
                p.level_low,
                p.level_mid,
                p.level_high,
                p.peak,
                p.segment[0],
                p.segment[1],
                p.curve,
                p.key_face,
                p.key_edge,
                p.key_shadow,
                p.display,
                p.display_dim,
                p.backdrop,
            ];
            assert!(roles.into_iter().all(indexed), "{}", p.name);
        }
    }
}
