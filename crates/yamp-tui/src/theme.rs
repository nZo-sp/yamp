//! TUI themes (spec 049): a drawing [`UiStyle`] (classic borders or filled surfaces) and
//! a [`Palette`] mapping every semantic colour role to a [`Style`]. Views ask the
//! [`Theme`] for a role instead of naming a colour.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear};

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
    /// The session name on the label and the stopped counter.
    pub ink: Color,
}

/// The cassette's own colours (amber/grey): `terminal` and `amber` use them as they are.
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
    ink: Color::White,
};

/// The deck in the 256-colour palettes: white ink as an `Indexed` colour.
const DECK_256: Deck = Deck {
    ink: Color::Indexed(255),
    ..DECK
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
    /// An EQ slider's bar below 0 dB (a boost is `level_low`).
    pub cut: Style,
    // Data.
    pub segment: [Style; 2],
    pub curve: Style,
    // Devices.
    pub key_face: Style,
    pub key_edge: Style,
    pub key_shadow: Style,
    /// The compact layout's one-line keys, not pressed.
    pub key_flat: Style,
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
    cut: fg(Color::Blue),
    segment: [fg(Color::Cyan), fg(Color::Blue)],
    curve: fg(Color::LightCyan),
    key_face: fg(Color::Black).bg(Color::Gray),
    key_edge: fg(Color::Gray),
    key_shadow: fg(Color::DarkGray),
    key_flat: fg(Color::White).bg(Color::DarkGray),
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
    cut: fg(ix(33)),
    segment: [fg(ix(44)), fg(ix(33))],
    curve: fg(ix(87)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    key_flat: fg(ix(252)).bg(ix(239)),
    display: fg(ix(87)),
    display_dim: fg(ix(37)),
    deck: Deck {
        stripe_top: ix(44),
        stripe_bottom: ix(30),
        ..DECK_256
    },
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
    cut: fg(ix(67)),
    segment: [fg(ix(208)), fg(ix(172))],
    curve: fg(ix(214)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    key_flat: fg(ix(252)).bg(ix(238)),
    display: fg(ix(214)),
    display_dim: fg(ix(130)),
    deck: DECK_256,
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
    cut: fg(ix(75)),
    segment: [fg(ix(39)), fg(ix(75))],
    curve: fg(ix(81)),
    key_face: fg(ix(16)).bg(ix(250)),
    key_edge: fg(ix(255)),
    key_shadow: fg(ix(242)),
    key_flat: fg(ix(235)).bg(ix(250)),
    display: fg(ix(22)),
    display_dim: fg(ix(65)),
    deck: Deck {
        stripe_top: ix(33),
        stripe_bottom: ix(25),
        ..DECK_256
    },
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

/// A bordered block with rounded corners: the one border of the classic style.
pub fn block<'a>() -> Block<'a> {
    Block::bordered().border_type(BorderType::Rounded)
}

/// The top row of a filled panel.
enum Top<'a> {
    /// A title strip: the whole row in this style (its background), the title on it.
    Strip(Style, Line<'a>),
    /// No title: a half-block cap in the edge colour.
    Cap,
}

fn bg_of(s: Style) -> Color {
    s.bg.unwrap_or(Color::Reset)
}

/// The foreground colour of a role (the terminal's default when it has none).
pub fn fg_of(s: Style) -> Color {
    s.fg.unwrap_or(Color::Reset)
}

/// Chrome (spec 049 D8): the one place that draws panes, boxes, popups and the backdrop.
impl Theme {
    pub fn is_filled(&self) -> bool {
        self.style == UiStyle::Filled
    }

    /// A pane (F1) over `area`; returns the inside (1 cell in on every side, in both
    /// styles). Classic: focused = bold accent border and title, else a dim border. Filled:
    /// a panel whose title strip and edges are accent when focused (popups take the focus,
    /// so no pane is focused under one).
    pub fn pane<'a>(
        &self,
        f: &mut Frame,
        area: Rect,
        title: impl Into<Line<'a>>,
        focused: bool,
    ) -> Rect {
        let title = title.into();
        let p = self.palette;
        if self.is_filled() {
            let (strip, edge) = if focused {
                (self.accent_fill().bold(), fg_of(p.accent))
            } else {
                (self.strip_text(), bg_of(self.surface(Surface::Panel)))
            };
            return self.panel(f.buffer_mut(), area, self.top(title, strip), edge);
        }
        let b = block().title(title);
        let b = if focused {
            let accent = p.accent.bold();
            b.border_style(accent).title_style(accent)
        } else {
            b.border_style(p.dim)
        };
        let inner = b.inner(area);
        f.render_widget(b, area);
        inner
    }

    /// A box that is never focused, with a plain border (the player box, the deck, the
    /// song modal's parts); returns the inside. Filled: a panel with a dim title strip, or
    /// a cap without a title.
    pub fn boxed<'a>(&self, f: &mut Frame, area: Rect, title: impl Into<Line<'a>>) -> Rect {
        let title = title.into();
        if self.is_filled() {
            let edge = bg_of(self.surface(Surface::Panel));
            return self.panel(
                f.buffer_mut(),
                area,
                self.top(title, self.strip_text()),
                edge,
            );
        }
        let b = block().title(title);
        let inner = b.inner(area);
        f.render_widget(b, area);
        inner
    }

    /// A box over `r` that floats above the view (P1): the backdrop from the top of the
    /// screen to the bottom of `main` (so the key bar below stays readable), then the
    /// cleared box with an accent title (filled: an accent title strip). Returns the inside.
    pub fn floating(&self, f: &mut Frame, main: Rect, r: Rect, title: &str) -> Rect {
        let buf = f.buffer_mut();
        let under = Rect::new(buf.area.x, buf.area.y, buf.area.width, main.bottom());
        self.backdrop(buf, under);
        if self.is_filled() {
            let top = Top::Strip(self.accent_fill().bold(), Line::raw(title.to_string()));
            return self.panel(buf, r, top, bg_of(self.surface(Surface::Panel)));
        }
        let b = block()
            .title(title.to_string())
            .title_style(self.palette.accent.bold());
        let inner = b.inner(r);
        f.render_widget(Clear, r);
        f.render_widget(b, r);
        inner
    }

    /// A floating box over `area` with a 2-cell margin left/right, 1 top/bottom; returns
    /// the inside.
    pub fn popup(&self, f: &mut Frame, area: Rect, title: &str) -> Rect {
        self.floating(f, area, area.inner(Margin::new(2, 1)), title)
    }

    /// A toast box over `r` (cleared), its edge in `edge` (`fg` only); returns the inside
    /// with a 1-cell padding left/right. Filled: a panel with a top cap, no title.
    pub fn toast(&self, f: &mut Frame, r: Rect, edge: Style) -> Rect {
        let inner = if self.is_filled() {
            let color = edge.fg.unwrap_or(bg_of(self.palette.strip));
            self.panel(f.buffer_mut(), r, Top::Cap, color)
        } else {
            let b = block().border_style(edge);
            let inner = b.inner(r);
            f.render_widget(Clear, r);
            f.render_widget(b, r);
            inner
        };
        inner.inner(Margin::new(1, 0))
    }

    /// The nav pane's frame (N1): classic, a box titled `title` with the `right` titles
    /// right-aligned on its border; filled, a capped panel (the titles go in the inside row,
    /// see [`Theme::nav_titles`]). Returns the inside.
    pub fn nav_frame(
        &self,
        f: &mut Frame,
        area: Rect,
        title: &Line<'static>,
        right: &[Line<'static>],
    ) -> Rect {
        if self.is_filled() {
            let edge = bg_of(self.surface(Surface::Panel));
            return self.panel(f.buffer_mut(), area, Top::Cap, edge);
        }
        let mut b = block().title(title.clone());
        for r in right {
            b = b.title(r.clone().right_aligned());
        }
        let inner = b.inner(area);
        f.render_widget(b, area);
        inner
    }

    /// Filled only: the nav titles right-aligned in the inside row, after the section chips
    /// that take `used` cells, if they fit.
    pub fn nav_titles(
        &self,
        buf: &mut Buffer,
        inner: Rect,
        used: u16,
        title: &Line<'static>,
        right: &[Line<'static>],
    ) {
        if !self.is_filled() || inner.height == 0 {
            return;
        }
        let spans: Vec<Span> = right
            .iter()
            .rev()
            .chain(std::iter::once(title))
            .flat_map(|l| l.spans.iter().cloned())
            .collect();
        let line = Line::from(spans);
        let w = line.width() as u16;
        if used + 1 + w <= inner.width {
            let r = Rect::new(inner.right() - w, inner.y, w, 1);
            buf.set_line(r.x, r.y, &line, w);
        }
    }

    /// A nav section label's style: the current section stands out.
    pub fn nav_chip(&self, current: bool) -> Style {
        match (self.style, current) {
            (UiStyle::Classic, true) => self.palette.cursor.bold(),
            (UiStyle::Classic, false) => Style::new(),
            (UiStyle::Filled, true) => self.accent_fill().bold(),
            (UiStyle::Filled, false) => self.palette.surface_alt.patch(self.palette.text),
        }
    }

    /// A list cursor: `cursor` in the focused pane, `cursor_inactive` elsewhere.
    pub fn cursor(&self, focused: bool) -> Style {
        if focused {
            self.palette.cursor
        } else {
            self.palette.cursor_inactive
        }
    }

    /// The 1-cell gap between nav sections.
    pub fn nav_sep(&self) -> Span<'static> {
        match self.style {
            UiStyle::Classic => Span::styled("│", self.palette.dim),
            UiStyle::Filled => Span::raw(" "),
        }
    }

    /// Dims every cell of `area` (clipped to the buffer) with the fixed `backdrop` style:
    /// the text behind stays readable, and dimming twice (stacked popups) looks the same as
    /// once.
    pub fn backdrop(&self, buf: &mut Buffer, area: Rect) {
        let style = self.palette.backdrop.not_bold();
        buf.set_style(area.intersection(buf.area), style);
    }

    /// Filled only: paints a data display (`area`) with the `screen` surface and the
    /// `display` text colour.
    pub fn screen(&self, buf: &mut Buffer, area: Rect) {
        if self.is_filled() {
            let style = self.palette.screen.patch(self.palette.display);
            buf.set_style(area.intersection(buf.area), style);
        }
    }

    /// Paints `area` with a surface and the text colour (nothing in the classic style).
    pub fn fill(&self, buf: &mut Buffer, area: Rect, s: Surface) {
        let style = self.surface(s).patch(self.text());
        if style != Style::new() {
            buf.set_style(area.intersection(buf.area), style);
        }
    }

    /// Key hints: each entry's keys bold on an accent fill (like the key bar), then its
    /// label in plain text, entries two cells apart. Bright, so they stand out from the
    /// dimmed key bar while a popup is open.
    pub fn hints(&self, entries: &[(&str, &str)]) -> Line<'static> {
        let key_style = self.accent_fill().bold();
        let mut spans = Vec::new();
        for (i, (keys, label)) in entries.iter().enumerate() {
            spans.push(Span::raw(if i == 0 { " " } else { "  " }));
            spans.push(Span::styled(keys.to_string(), key_style));
            spans.push(Span::raw(format!(" {label}")));
        }
        Line::from(spans)
    }

    /// An unfocused title strip: `strip` background, `dim` text.
    fn strip_text(&self) -> Style {
        self.palette.strip.patch(self.palette.dim)
    }

    fn top<'a>(&self, title: Line<'a>, strip: Style) -> Top<'a> {
        if title.width() == 0 {
            Top::Cap
        } else {
            Top::Strip(strip, title)
        }
    }

    /// A filled panel (spec 049 D7) over `area`: the top row (strip or cap), half-cell
    /// edges `▐ ▌ ▀` in `edge` with rounded corners, the inside cleared to `surface` +
    /// `text`. The outer half of each edge cell keeps its background (the `base` fill or a
    /// backdrop). Returns the same inside as a bordered block.
    fn panel(&self, buf: &mut Buffer, area: Rect, top: Top, edge: Color) -> Rect {
        let inner = block().inner(area);
        let area = area.intersection(buf.area);
        if area.width < 2 || area.height == 0 {
            return inner;
        }
        let body = self.surface(Surface::Panel).patch(self.text());
        let base = bg_of(self.surface(Surface::Base));
        for y in inner.top()..inner.bottom() {
            for x in inner.left()..inner.right() {
                if let Some(c) = buf.cell_mut((x, y)) {
                    c.reset();
                    c.set_style(body);
                }
            }
        }
        let mut half = |x: u16, y: u16, sym: &str, color: Color| {
            if let Some(c) = buf.cell_mut((x, y)) {
                let bg = if c.bg == Color::Reset { base } else { c.bg };
                c.reset();
                c.set_symbol(sym).set_fg(color).set_bg(bg);
            }
        };
        let (l, r, t) = (area.left(), area.right() - 1, area.top());
        let b = area.bottom() - 1;
        for y in t + 1..b {
            half(l, y, "▐", edge);
            half(r, y, "▌", edge);
        }
        if b > t {
            half(l, b, "▝", edge);
            half(r, b, "▘", edge);
            for x in l + 1..r {
                half(x, b, "▀", edge);
            }
        }
        match top {
            Top::Cap => {
                half(l, t, "▗", edge);
                half(r, t, "▖", edge);
                for x in l + 1..r {
                    half(x, t, "▄", edge);
                }
            }
            Top::Strip(style, title) => {
                let color = bg_of(style);
                half(l, t, "▐", color);
                half(r, t, "▌", color);
                let row = Rect::new(l + 1, t, r - l - 1, 1);
                for x in row.left()..row.right() {
                    let c = &mut buf[(x, t)];
                    c.reset();
                    c.set_style(style);
                }
                ratatui::widgets::Widget::render(title, row, buf);
            }
        }
        inner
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
        assert_eq!(p.cut, Style::new().fg(Color::Blue));
        assert_eq!(
            p.segment,
            [Color::Cyan, Color::Blue].map(|c| Style::new().fg(c))
        );
        assert_eq!(p.curve, Style::new().fg(Color::LightCyan));
        assert_eq!(p.key_face, Style::new().fg(Color::Black).bg(Color::Gray));
        assert_eq!(
            [p.key_edge, p.key_shadow],
            [Color::Gray, Color::DarkGray].map(|c| Style::new().fg(c))
        );
        assert_eq!(
            p.key_flat,
            Style::new().fg(Color::White).bg(Color::DarkGray)
        );
        assert_eq!(p.display, Style::new());
        assert_eq!(p.display_dim, Style::new().dim());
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
    fn classic_terminal_pane_is_the_original_block() {
        let backend = ratatui::backend::TestBackend::new(20, 6);
        let mut term = ratatui::Terminal::new(backend).unwrap();
        let theme = Theme::default();
        term.draw(|f| {
            let a = theme.pane(f, Rect::new(0, 0, 10, 3), " A ", true);
            let b = theme.pane(f, Rect::new(10, 0, 10, 3), " B ", false);
            assert_eq!((a, b), (Rect::new(1, 1, 8, 1), Rect::new(11, 1, 8, 1)));
        })
        .unwrap();
        let buf = term.backend().buffer();
        let look = |x: u16| (buf[(x, 0)].fg, buf[(x, 0)].modifier);
        assert_eq!(buf[(0, 0)].symbol(), "╭");
        assert_eq!(buf[(2, 0)].symbol(), "A");
        assert_eq!(look(0), (Color::Cyan, Modifier::BOLD), "focused border");
        assert_eq!(look(2), (Color::Cyan, Modifier::BOLD), "focused title");
        assert_eq!(look(10), (Color::Reset, Modifier::DIM), "unfocused border");
        assert_eq!(look(12), (Color::Reset, Modifier::DIM), "unfocused title");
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
                p.cut,
                p.segment[0],
                p.segment[1],
                p.curve,
                p.key_face,
                p.key_edge,
                p.key_shadow,
                p.key_flat,
                p.display,
                p.display_dim,
                p.backdrop,
            ];
            assert!(roles.into_iter().all(indexed), "{}", p.name);
            let d = p.deck;
            let deck = [
                d.frame,
                d.print,
                d.glass,
                d.glass_edge,
                d.counter,
                d.tape,
                d.pack_edge,
                d.hub,
                d.spoke,
                d.stripe_top,
                d.stripe_bottom,
                d.dim,
                d.ink,
            ];
            assert!(
                deck.iter().all(|c| matches!(c, Color::Indexed(_))),
                "{} deck",
                p.name
            );
        }
    }
}
