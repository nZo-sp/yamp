//! The list pane (spec 011, L1/L2): a filter row as row 0, then the items, with a cursor,
//! scrolling and mouse rows. The owner keeps the items and gives one display line per item
//! ([`ListPane::set_lines`]); the filter matches those lines with [`Fuzzy`] as you type.
//! An owner that also gives each item's tags ([`ListPane::set_tagged_lines`]) gets the
//! tag terms of [`crate::tag_filter`] in its filter row (spec 014 D2–D5). An owner can
//! also opt in to a marked-item selection ([`ListPane::selectable`], spec 014 D6/D7/D14).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::Action;
use crate::fuzzy::Fuzzy;
use crate::mouse::{Hit, Hits, ListId};
use crate::route::{Binding, Ctx, Flow, KeyLayer, KeyPat, Phase, lookup};
use crate::tag_filter;
use crate::theme::{Surface, Theme};

/// A list key an owner pane forwards to its [`ListPane`] (spec 024 *Shared list keys*):
/// each pane's table maps these keys with its own help text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListAction {
    Up,
    Down,
    Top,
    Bottom,
    PageUp,
    PageDown,
    /// `Ins`: toggle the cursor's mark and move down.
    Mark,
    /// `*`: mark every shown item (again: none).
    MarkAll,
    /// `/`: go to the filter row.
    Filter,
}

/// The list movement patterns (`↑↓ g G Home End PgUp PgDn`), each as `$wrap(ListAction)`.
macro_rules! list_moves {
    ($wrap:path) => {
        &[
            (KeyPat::plain(KeyCode::Up), $wrap(ListAction::Up)),
            (KeyPat::plain(KeyCode::Down), $wrap(ListAction::Down)),
            (KeyPat::plain(KeyCode::Char('g')), $wrap(ListAction::Top)),
            (KeyPat::plain(KeyCode::Home), $wrap(ListAction::Top)),
            (KeyPat::plain(KeyCode::Char('G')), $wrap(ListAction::Bottom)),
            (KeyPat::plain(KeyCode::End), $wrap(ListAction::Bottom)),
            (KeyPat::plain(KeyCode::PageUp), $wrap(ListAction::PageUp)),
            (
                KeyPat::plain(KeyCode::PageDown),
                $wrap(ListAction::PageDown),
            ),
        ]
    };
}
pub(crate) use list_moves;

/// A filter row's keys (spec 024 `Filter`), the Search field's too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKey {
    /// A typed char.
    Type,
    Backspace,
    /// `C-u`: clear the query.
    Clear,
    /// `C-w`: delete the last word.
    DeleteWord,
    /// `Esc`: clear the query, then leave the row.
    Esc,
    /// `↓`: go to the items.
    Down,
    /// `⏎`: go to the items (the Search field searches).
    Enter,
    /// `↑`: stays on the row.
    Up,
}

/// `C-u` / `C-w` on a filter row (`Backspace` is grouped with them).
const FILTER_ERASE: &[(KeyPat, FilterKey)] = &[
    (KeyPat::ctrl(KeyCode::Char('u')), FilterKey::Clear),
    (KeyPat::ctrl(KeyCode::Char('w')), FilterKey::DeleteWord),
    (KeyPat::any(KeyCode::Backspace), FilterKey::Backspace),
];

/// The filter row's table (help section `Filter`). `← → Home End` aren't the row's: they
/// go on to the global keys (`←`/`→` seek).
pub const FILTER_KEYS: &[Binding<FilterKey>] = &[
    Binding {
        pats: &[(
            KeyPat::text(KeyModifiers::CONTROL.union(KeyModifiers::ALT)),
            FilterKey::Type,
        )],
        keys: "type",
        help: "filter as you type (fzf syntax: ^ $ ' !)",
        bar: None,
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Down), FilterKey::Down),
            (KeyPat::any(KeyCode::Enter), FilterKey::Enter),
            (KeyPat::any(KeyCode::Up), FilterKey::Up),
        ],
        keys: "↓ ⏎",
        help: "go to the items",
        bar: Some("items"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), FilterKey::Esc)],
        keys: "Esc",
        help: "clear the query, then go to the items",
        bar: Some("clear"),
    },
    Binding {
        pats: &[],
        keys: "← → Home End",
        help: "move the text cursor",
        bar: None,
    },
    Binding {
        pats: FILTER_ERASE,
        keys: "C-u  C-w",
        help: "clear before the cursor / delete word",
        bar: None,
    },
];

/// The Search pane's filter row (help section `Search field`): `⏎` searches.
pub const SEARCH_FIELD_KEYS: &[Binding<FilterKey>] = &[
    Binding {
        pats: &[(
            KeyPat::text(KeyModifiers::CONTROL.union(KeyModifiers::ALT)),
            FilterKey::Type,
        )],
        keys: "type",
        help: "the query for the provider",
        bar: None,
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Enter), FilterKey::Enter)],
        keys: "⏎",
        help: "search",
        bar: Some("search"),
    },
    Binding {
        pats: &[
            (KeyPat::any(KeyCode::Down), FilterKey::Down),
            (KeyPat::any(KeyCode::Up), FilterKey::Up),
        ],
        keys: "↓",
        help: "go to the results",
        bar: Some("results"),
    },
    Binding {
        pats: &[(KeyPat::any(KeyCode::Esc), FilterKey::Esc)],
        keys: "Esc",
        help: "clear the query, then go to the results",
        bar: Some("clear"),
    },
    Binding {
        pats: &[],
        keys: "← → Home End",
        help: "move the text cursor",
        bar: None,
    },
    Binding {
        pats: FILTER_ERASE,
        keys: "C-u  C-w",
        help: "clear before the cursor / delete word",
        bar: None,
    },
];

#[derive(Debug, Default)]
pub struct ListPane {
    /// One display line per item (the owner's order).
    lines: Vec<String>,
    /// Each item's tags, when the owner gives them: the query then has tag terms.
    tags: Option<Vec<Vec<String>>>,
    query: String,
    /// The query's fuzzy text: the whole query, or without its tag terms.
    text: String,
    /// Indices into `lines` matching the query: all in order when blank, else best first.
    shown: Vec<usize>,
    /// Cursor into `shown` (meaningless while `on_filter`).
    selected: usize,
    /// The cursor is on the filter row.
    on_filter: bool,
    /// Tail mode (logs): a cursor on the last item stays on the last item as items arrive.
    tail: bool,
    /// Search mode (Download, S4): the query doesn't filter the items, `⏎` submits it.
    search: bool,
    /// `Ins` / `*` mark items (D6).
    selectable: bool,
    /// Marked items (indices into `lines`), shown or not (D7).
    marked: BTreeSet<usize>,
    /// The first shown item on screen, kept across frames so the list scrolls smoothly.
    offset: Cell<usize>,
    /// Item rows at the last draw (paging).
    height: Cell<usize>,
    fuzzy: RefCell<Fuzzy>,
}

/// What a key did to the pane (the owner turns it into an [`Action`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    /// Cursor or query changed (redraw).
    Moved,
    /// Not a list key: the owner's item keys, then the global map.
    Ignored,
    /// Search mode: `⏎` on the filter row; the owner runs [`ListPane::query`]. The cursor
    /// has left the filter row.
    Submit,
}

impl ListPane {
    /// A pane that follows its last item (see `tail`).
    pub fn tail() -> Self {
        Self {
            tail: true,
            ..Self::default()
        }
    }

    /// A pane whose filter row is a search field (see `search`), starting on that row.
    pub fn search() -> Self {
        Self {
            search: true,
            on_filter: true,
            ..Self::default()
        }
    }

    /// A pane with a selection: `Ins` toggles the cursor's item and moves down, `*` marks
    /// every shown item, or unmarks them if all are marked.
    pub fn selectable() -> Self {
        Self {
            selectable: true,
            ..Self::default()
        }
    }

    /// The marked items, in list order. Marks survive filter changes; the owner keeps
    /// them meaningful across `set_lines` (indices past the end are dropped).
    pub fn marked(&self) -> Vec<usize> {
        self.marked.iter().copied().collect()
    }

    pub fn set_marked(&mut self, items: impl IntoIterator<Item = usize>) {
        let len = self.lines.len();
        self.marked = items.into_iter().filter(|&i| i < len).collect();
    }

    pub fn clear_marked(&mut self) {
        self.marked.clear();
    }

    /// Replaces the lines. The cursor goes to item `keep` (an index into the new lines) if
    /// it is shown, else stays on its row (clamped); in tail mode a cursor that was on the
    /// last item stays on the last item.
    pub fn set_lines(&mut self, lines: Vec<String>, keep: Option<usize>) {
        let at_end = self.tail && self.selected + 1 >= self.shown.len();
        self.lines = lines;
        self.tags = None;
        self.refilter(keep);
        if at_end {
            self.selected = self.shown.len().saturating_sub(1);
        }
    }

    /// [`Self::set_lines`] with each item's tags (same length as `lines`), so the query
    /// can hold tag terms.
    pub fn set_tagged_lines(
        &mut self,
        lines: Vec<String>,
        tags: Vec<Vec<String>>,
        keep: Option<usize>,
    ) {
        debug_assert_eq!(lines.len(), tags.len());
        self.lines = lines;
        self.tags = Some(tags);
        self.refilter(keep);
    }

    fn refilter(&mut self, keep: Option<usize>) {
        let len = self.lines.len();
        self.marked.retain(|&i| i < len);
        self.shown = if self.search {
            (0..self.lines.len()).collect()
        } else if let Some(tags) = &self.tags {
            // Tag terms keep the list order; fuzzy text then ranks what is left.
            let parsed = tag_filter::parse(&self.query);
            let candidates: Vec<usize> = (0..self.lines.len())
                .filter(|&i| parsed.matches(&tags[i]))
                .collect();
            let lines: Vec<&str> = candidates.iter().map(|&i| self.lines[i].as_str()).collect();
            self.text = parsed.text;
            self.fuzzy
                .get_mut()
                .filter(&self.text, &lines)
                .into_iter()
                .map(|j| candidates[j])
                .collect()
        } else {
            self.text = self.query.clone();
            self.fuzzy.get_mut().filter(&self.query, &self.lines)
        };
        self.selected = keep
            .and_then(|k| self.shown.iter().position(|&i| i == k))
            .unwrap_or(self.selected)
            .min(self.shown.len().saturating_sub(1));
    }

    /// Empties the query (all items shown again, in order).
    #[cfg(test)]
    pub fn clear_query(&mut self) {
        self.edit_query(String::clear);
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// A non-blank query hides or reorders items (never in search mode).
    pub fn is_filtered(&self) -> bool {
        !self.search && !self.query.trim().is_empty()
    }

    /// The cursor is on the filter row (it then takes every printable key).
    pub fn on_filter(&self) -> bool {
        self.on_filter
    }

    /// The item under the cursor (an index into the lines); `None` on the filter row or
    /// when nothing is shown.
    pub fn selected_item(&self) -> Option<usize> {
        if self.on_filter {
            None
        } else {
            self.shown.get(self.selected).copied()
        }
    }

    /// Known tags completing the tag term being typed (D4); empty without item tags.
    pub fn tag_hint(&self) -> Vec<String> {
        let Some(tags) = &self.tags else {
            return Vec::new();
        };
        let mut known: Vec<&str> = tags.iter().flatten().map(String::as_str).collect();
        known.sort_unstable();
        known.dedup();
        tag_filter::hint(&self.query, &known)
    }

    /// The shown items, in display order.
    #[cfg(test)]
    pub fn shown(&self) -> &[usize] {
        &self.shown
    }

    /// Whether the cursor is on the last shown item (or nothing is shown).
    pub fn at_end(&self) -> bool {
        !self.on_filter && self.selected + 1 >= self.shown.len()
    }

    /// Moves the cursor to shown row `row` (mouse); false if there is no such row.
    pub fn select(&mut self, row: usize) -> bool {
        let ok = row < self.shown.len();
        if ok {
            self.selected = row;
            self.on_filter = false;
        }
        ok
    }

    /// Moves the cursor to item `item` if it is shown; false otherwise.
    pub fn select_item(&mut self, item: usize) -> bool {
        match self.shown.iter().position(|&i| i == item) {
            Some(row) => self.select(row),
            None => false,
        }
    }

    /// Wheel: moves the cursor by `rows` (negative = up), clamped to the items; it never
    /// enters the filter row.
    pub fn scroll(&mut self, rows: i16) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() - 1;
        let from = if self.on_filter { 0 } else { self.selected };
        self.selected = from.saturating_add_signed(isize::from(rows)).min(last);
        self.on_filter = false;
    }

    fn edit_query(&mut self, f: impl FnOnce(&mut String)) {
        let before = self.query.clone();
        f(&mut self.query);
        if self.query != before {
            self.selected = 0;
            self.refilter(None);
        }
    }

    fn enter_items(&mut self) {
        self.on_filter = false;
        self.selected = 0;
    }

    /// A filter row key (L2, F3), looked up in [`FILTER_KEYS`] (the search field:
    /// [`SEARCH_FIELD_KEYS`]): typed text, `Backspace`, `C-u`, `C-w` edit the query, `↓`/`⏎`
    /// go to the first item (the search field's `⏎` submits), `Esc` clears the query or
    /// leaves the row (even with no items). Call only while [`Self::on_filter`].
    pub fn filter_key(&mut self, key: KeyEvent) -> ListKey {
        let table = if self.search {
            SEARCH_FIELD_KEYS
        } else {
            FILTER_KEYS
        };
        let Some(k) = lookup(&[table], key, Phase::Bubble) else {
            return ListKey::Ignored;
        };
        match k {
            FilterKey::Type => {
                if let KeyCode::Char(c) = key.code {
                    self.edit_query(|q| q.push(c));
                }
            }
            FilterKey::Clear => self.edit_query(String::clear),
            FilterKey::DeleteWord => self.edit_query(|q| {
                let keep = q.trim_end().rfind(' ').map_or(0, |i| i + 1);
                q.truncate(keep);
            }),
            FilterKey::Backspace => self.edit_query(|q| {
                q.pop();
            }),
            FilterKey::Esc if !self.query.is_empty() => self.edit_query(String::clear),
            // An empty query and no items: Esc still leaves, so the owner's keys work.
            FilterKey::Esc => self.enter_items(),
            FilterKey::Enter if self.search => {
                self.enter_items();
                return ListKey::Submit;
            }
            FilterKey::Down | FilterKey::Enter => {
                if !self.shown.is_empty() {
                    self.enter_items();
                }
            }
            FilterKey::Up => {}
        }
        ListKey::Moved
    }

    /// [`Self::filter_key`] as an [`Action`] (`Redraw` or `Ignored`).
    pub fn filter_action(&mut self, key: KeyEvent) -> Action {
        match self.filter_key(key) {
            ListKey::Ignored => Action::Ignored,
            ListKey::Moved | ListKey::Submit => Action::Redraw,
        }
    }

    /// A list action on the items (L2, F3): `↑` on the first item or `/` goes to the
    /// filter row; `Mark`/`MarkAll` only in a [`Self::selectable`] pane. True when the
    /// pane took it (redraw).
    pub fn list(&mut self, action: ListAction) -> bool {
        let last = self.shown.len().saturating_sub(1);
        let page = self.height.get().max(1);
        match action {
            ListAction::Mark if self.selectable => {
                if let Some(item) = self.selected_item() {
                    if !self.marked.remove(&item) {
                        self.marked.insert(item);
                    }
                    self.selected = (self.selected + 1).min(last);
                }
            }
            ListAction::MarkAll if self.selectable => {
                if self.shown.iter().all(|i| self.marked.contains(i)) {
                    for i in &self.shown {
                        self.marked.remove(i);
                    }
                } else {
                    self.marked.extend(self.shown.iter().copied());
                }
            }
            ListAction::Mark | ListAction::MarkAll => return false,
            ListAction::Up if self.selected == 0 => self.on_filter = true,
            ListAction::Up => self.selected -= 1,
            ListAction::Down => self.selected = (self.selected + 1).min(last),
            ListAction::Top => self.selected = 0,
            ListAction::Bottom => self.selected = last,
            ListAction::PageUp => self.selected = self.selected.saturating_sub(page),
            ListAction::PageDown => self.selected = (self.selected + page).min(last),
            ListAction::Filter => self.on_filter = true,
        }
        true
    }

    /// [`Self::filter_key`] on the filter row, else the generic list keys
    /// ([`tests::LIST_KEYS`]) on the items.
    #[cfg(test)]
    pub fn on_key(&mut self, key: KeyEvent) -> ListKey {
        if self.on_filter {
            return self.filter_key(key);
        }
        match lookup(&[tests::LIST_KEYS], key, Phase::Bubble) {
            Some(a) if self.list(a) => ListKey::Moved,
            _ => ListKey::Ignored,
        }
    }

    /// Draws the filter row on the first row of `area` and the shown items below it, each
    /// made by `row(item, marks)` (`marks` = matched `char` indices of its line; empty when
    /// not filtered). `empty` is shown when there are no items at all. The cursor row is
    /// reversed; the item rows are `list`'s mouse rows; a click on the filter row presses
    /// `/` (only while the cursor is elsewhere).
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        hits: &Hits,
        list: ListId,
        focused: bool,
        empty: &str,
        theme: &Theme,
        row: impl FnMut(usize, &[usize]) -> Line<'static>,
    ) {
        self.draw_with(f, area, hits, list, focused, empty, "", None, theme, row);
    }

    /// [`Self::draw`] with `info` (dim, right of the filter row, before the count) and a
    /// `header` row between the filter row and the items (table column names).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_with(
        &self,
        f: &mut Frame,
        area: Rect,
        hits: &Hits,
        list: ListId,
        focused: bool,
        empty: &str,
        info: &str,
        header: Option<Line<'static>>,
        theme: &Theme,
        mut row: impl FnMut(usize, &[usize]) -> Line<'static>,
    ) {
        let p = theme.palette;
        if area.is_empty() {
            return;
        }
        let filter = Rect { height: 1, ..area };
        let mut items = Rect {
            y: area.y + 1,
            height: area.height - 1,
            ..area
        };
        self.draw_filter(f, filter, focused, info, theme);
        if let Some(header) = header
            && items.height > 0
        {
            f.render_widget(header, Rect { height: 1, ..items });
            items.y += 1;
            items.height -= 1;
        }
        // A click on the row goes to it; once there, a click must not type a `/`.
        if !self.on_filter {
            hits.push(
                filter,
                Hit::Key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)),
            );
        }
        let height = usize::from(items.height);
        self.height.set(height);
        if self.shown.is_empty() {
            let msg = if self.lines.is_empty() {
                empty
            } else {
                "no match"
            };
            f.render_widget(Paragraph::new(format!(" {msg}")).style(p.dim), items);
            return;
        }
        let offset = self.window(height);
        let filtered = self.is_filtered();
        let mut fuzzy = self.fuzzy.borrow_mut();
        let lines: Vec<Line> = self.shown[offset..]
            .iter()
            .take(height)
            .map(|&i| {
                let marks = if filtered {
                    fuzzy.highlights(&self.text, &self.lines[i])
                } else {
                    Vec::new()
                };
                row(i, &marks)
            })
            .collect();
        // Filled: zebra rows (by item position, so they don't flicker on scroll).
        for y in 0..lines.len().min(height) {
            if (offset + y) % 2 == 1 {
                let r = Rect {
                    y: items.y + y as u16,
                    height: 1,
                    ..items
                };
                theme.fill(f.buffer_mut(), r, Surface::PanelAlt);
            }
        }
        f.render_widget(Paragraph::new(lines), items);
        let marked = p.highlight.bold();
        for (y, i) in self.shown[offset..].iter().take(height).enumerate() {
            if self.marked.contains(i) {
                let r = Rect {
                    y: items.y + y as u16,
                    height: 1,
                    ..items
                };
                f.buffer_mut().set_style(r, marked);
            }
        }
        if !self.on_filter && self.selected >= offset && self.selected < offset + height {
            let cursor = Rect {
                y: items.y + (self.selected - offset) as u16,
                height: 1,
                ..items
            };
            f.buffer_mut().set_style(cursor, theme.cursor(focused));
        }
        hits.push(
            items,
            Hit::List {
                list,
                first: offset,
            },
        );
    }

    /// The first shown item on screen for `height` rows: the cursor stays in view, moving
    /// the window as little as possible.
    fn window(&self, height: usize) -> usize {
        let height = height.max(1);
        let mut offset = self.offset.get();
        if !self.on_filter {
            offset = offset.min(self.selected);
            if self.selected >= offset + height {
                offset = self.selected + 1 - height;
            }
        }
        offset = offset.min(self.shown.len().saturating_sub(height));
        self.offset.set(offset);
        offset
    }

    fn draw_filter(&self, f: &mut Frame, area: Rect, focused: bool, info: &str, theme: &Theme) {
        let p = theme.palette;
        let editing = self.on_filter && focused;
        let prompt = Span::styled(" / ", p.accent.bold());
        let placeholder = if self.search {
            "search, ⏎ to run"
        } else {
            "filter"
        };
        let line = if self.query.is_empty() && !editing {
            Line::from(vec![prompt, Span::styled(placeholder, p.dim)])
        } else {
            Line::from(vec![prompt, Span::styled(self.query.as_str(), p.highlight)])
        };
        if self.on_filter {
            f.buffer_mut().set_style(area, theme.cursor(focused));
        }
        f.render_widget(line, area);
        let mut right = info.to_string();
        if !self.marked.is_empty() {
            if !right.is_empty() {
                right.push_str(" · ");
            }
            right.push_str(&format!("{} selected", self.marked.len()));
        }
        if self.is_filtered() {
            if !right.is_empty() {
                right.push_str(" · ");
            }
            right.push_str(&format!("{}/{}", self.shown.len(), self.lines.len()));
        }
        if !right.is_empty() {
            right.push(' ');
        }
        // Tag hint (D4): as many as fit between the query and the info.
        let used = 3 + self.query.chars().count() + 2 + right.chars().count();
        let mut room = usize::from(area.width).saturating_sub(used);
        let mut hint = String::new();
        for t in self.tag_hint() {
            let item = format!("#{t} ");
            if item.chars().count() > room {
                break;
            }
            room -= item.chars().count();
            hint.push_str(&item);
        }
        if !hint.is_empty() || !right.is_empty() {
            let line = Line::from(vec![
                Span::styled(hint, p.accent),
                Span::styled(right, p.dim),
            ]);
            f.render_widget(line.right_aligned(), area);
        }
        if editing {
            let x = area.x + 3 + self.query.chars().count() as u16;
            f.set_cursor_position(Position::new(x.min(area.right().saturating_sub(1)), area.y));
        }
    }
}

/// `text` as spans in `base`, the chars at `marks` (sorted `char` indices) in `mark`
/// (the `highlight` role) bold on top of it.
pub fn highlighted(text: &str, marks: &[usize], base: Style, mark: Style) -> Vec<Span<'static>> {
    let mark = base.patch(mark).bold();
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_marked = false;
    let mut next = marks.iter().peekable();
    for (i, c) in text.chars().enumerate() {
        let marked = next.next_if_eq(&&i).is_some();
        if marked != run_marked && !run.is_empty() {
            let style = if run_marked { mark } else { base };
            spans.push(Span::styled(std::mem::take(&mut run), style));
        }
        run_marked = marked;
        run.push(c);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_marked { mark } else { base }));
    }
    spans
}

/// [`highlighted`] over consecutive parts of one line, each in its own style (`marks`
/// index the whole line).
pub fn highlighted_parts(
    parts: &[(&str, Style)],
    marks: &[usize],
    mark: Style,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut start = 0;
    for (text, style) in parts {
        let len = text.chars().count();
        let local: Vec<usize> = marks
            .iter()
            .filter(|&&m| m >= start && m < start + len)
            .map(|m| m - start)
            .collect();
        spans.extend(highlighted(text, &local, *style, mark));
        start += len;
    }
    spans
}

/// A pane's filter row as a layer (spec 024 `Filter`, [`FILTER_KEYS`]). It doesn't block:
/// keys it ignores (`←`/`→`, `Tab`, …) go on to the global keys.
impl KeyLayer for ListPane {
    fn on_key(&mut self, key: KeyEvent, phase: Phase, _: &mut Ctx) -> Flow<Action> {
        if phase == Phase::Capture {
            return Flow::Pass;
        }
        self.filter_action(key).or_pass()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::{Color, Modifier};

    /// The list keys every owner maps (moves, marks, `/`), for testing the pane alone.
    pub const LIST_KEYS: &[Binding<ListAction>] = &[
        Binding {
            pats: list_moves!(std::convert::identity),
            keys: "↑↓  g G  PgUp PgDn",
            help: "move",
            bar: None,
        },
        Binding {
            pats: &[
                (KeyPat::plain(KeyCode::Insert), ListAction::Mark),
                (KeyPat::plain(KeyCode::Char('*')), ListAction::MarkAll),
                (KeyPat::plain(KeyCode::Char('/')), ListAction::Filter),
            ],
            keys: "Ins  *  /",
            help: "mark / all / filter",
            bar: None,
        },
    ];

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn ch(c: char) -> KeyEvent {
        key(KeyCode::Char(c))
    }

    fn pane(lines: &[&str]) -> ListPane {
        let mut p = ListPane::default();
        p.set_lines(lines.iter().map(|s| s.to_string()).collect(), None);
        p
    }

    fn render(p: &ListPane, w: u16, h: u16) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let hits = Hits::default();
        t.draw(|f| {
            p.draw(
                f,
                f.area(),
                &hits,
                ListId::Logs,
                true,
                "empty",
                &Theme::default(),
                |i, _| Line::raw(p.lines[i].clone()),
            )
        })
        .unwrap();
        let buf = t.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn filter_row_is_reached_with_up_or_slash_and_left_with_down_enter_esc() {
        let mut p = pane(&["alpha", "beta", "gamma"]);
        assert_eq!(p.selected_item(), Some(0));
        p.on_key(key(KeyCode::Down));
        assert_eq!(p.on_key(ch('/')), ListKey::Moved);
        assert!(p.on_filter() && p.selected_item().is_none());
        p.on_key(key(KeyCode::Down));
        assert_eq!(p.selected_item(), Some(0), "↓ goes to the first item");
        p.on_key(key(KeyCode::Up));
        assert!(p.on_filter(), "↑ from the first item");
        p.on_key(key(KeyCode::Up));
        assert!(p.on_filter(), "↑ on the filter row stays");
        p.on_key(key(KeyCode::Enter));
        assert_eq!(p.selected_item(), Some(0));
        p.on_key(key(KeyCode::Up));
        p.on_key(key(KeyCode::Esc));
        assert_eq!(p.selected_item(), Some(0), "Esc with an empty query");
        // On the items, Esc and item keys are the owner's.
        assert_eq!(p.on_key(key(KeyCode::Esc)), ListKey::Ignored);
        assert_eq!(p.on_key(ch('d')), ListKey::Ignored);
        assert_eq!(p.on_key(ch('j')), ListKey::Ignored, "no j/k (F3)");
    }

    #[test]
    fn typing_filters_instantly_and_takes_every_printable_key() {
        let mut p = pane(&["alpha", "beta", "gamma", "delta"]);
        p.on_key(key(KeyCode::Up));
        for c in "ta".chars() {
            assert_eq!(p.on_key(ch(c)), ListKey::Moved);
        }
        assert_eq!(p.query(), "ta");
        assert!(p.is_filtered());
        let shown: Vec<_> = p.shown().to_vec();
        assert!(shown.contains(&1) && shown.contains(&3) && !shown.contains(&0));
        // space, n, q are text here; Tab and Alt keys are not.
        p.on_key(ch(' '));
        assert_eq!(p.query(), "ta ");
        assert_eq!(p.on_key(key(KeyCode::Tab)), ListKey::Ignored);
        assert_eq!(
            p.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT)),
            ListKey::Ignored
        );
        p.on_key(key(KeyCode::Backspace));
        assert_eq!(p.query(), "ta");
        // Esc clears a query, staying on the row; a second Esc goes to the items.
        p.on_key(key(KeyCode::Esc));
        assert!(p.on_filter() && !p.is_filtered());
        assert_eq!(p.shown(), [0, 1, 2, 3], "blank = all in order");
        p.on_key(key(KeyCode::Esc));
        assert_eq!(p.selected_item(), Some(0));
        // C-u / C-w.
        p.on_key(ch('/'));
        for c in "be ta".chars() {
            p.on_key(ch(c));
        }
        p.on_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(p.query(), "be ");
        p.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(p.query(), "");
        // No match: ↓ stays on the filter row.
        p.on_key(ch('z'));
        p.on_key(key(KeyCode::Down));
        assert!(p.on_filter() && p.shown().is_empty());
        // No items at all: Esc still leaves it.
        let mut e = ListPane::default();
        e.on_key(ch('/'));
        e.on_key(key(KeyCode::Esc));
        assert!(!e.on_filter() && e.selected_item().is_none());
    }

    #[test]
    fn moves_pages_and_clamps() {
        let lines: Vec<String> = (0..50).map(|i| format!("item {i}")).collect();
        let mut p = ListPane::default();
        p.set_lines(lines, None);
        render(&p, 20, 11); // 10 item rows
        p.on_key(key(KeyCode::PageDown));
        assert_eq!(p.selected_item(), Some(10));
        p.on_key(ch('G'));
        assert_eq!(p.selected_item(), Some(49));
        p.on_key(key(KeyCode::Down));
        assert_eq!(p.selected_item(), Some(49));
        p.on_key(key(KeyCode::PageUp));
        assert_eq!(p.selected_item(), Some(39));
        p.on_key(ch('g'));
        assert_eq!(p.selected_item(), Some(0));
        p.scroll(-3);
        assert_eq!(
            p.selected_item(),
            Some(0),
            "the wheel never enters the filter"
        );
        p.scroll(3);
        assert_eq!(p.selected_item(), Some(3));
        assert!(p.select(7) && !p.select(50));
        assert_eq!(p.selected_item(), Some(7));
        assert!(p.select_item(9));
        assert_eq!(p.selected_item(), Some(9));
    }

    #[test]
    fn set_lines_keeps_the_item_or_the_row_and_tail_follows() {
        let mut p = pane(&["a", "b", "c"]);
        p.select(1);
        p.set_lines(
            vec!["x".into(), "a".into(), "b".into(), "c".into()],
            Some(2),
        );
        assert_eq!(p.selected_item(), Some(2));
        p.set_lines(vec!["x".into()], None);
        assert_eq!(p.selected_item(), Some(0), "clamped");

        let mut t = ListPane::tail();
        t.set_lines(vec!["a".into()], None);
        t.set_lines(vec!["a".into(), "b".into()], None);
        assert_eq!(t.selected_item(), Some(1), "follows the tail");
        t.on_key(key(KeyCode::Up));
        t.set_lines(vec!["a".into(), "b".into(), "c".into()], Some(0));
        assert_eq!(t.selected_item(), Some(0), "not at the end: stays");
        assert!(!t.at_end());
    }

    #[test]
    fn draws_filter_row_count_and_highlights_the_cursor() {
        let mut p = pane(&["alpha", "beta", "gamma"]);
        let r = render(&p, 20, 4);
        assert!(r[0].starts_with(" / filter"), "{r:?}");
        assert!(r[1].starts_with("alpha"));
        p.on_key(key(KeyCode::Up));
        p.on_key(ch('b'));
        let r = render(&p, 20, 4);
        assert!(
            r[0].starts_with(" / b") && r[0].trim_end().ends_with("1/3"),
            "{r:?}"
        );
        assert!(r[1].starts_with("beta"));
        p.on_key(ch('z'));
        assert!(render(&p, 20, 4)[1].contains("no match"));
        let e = ListPane::default();
        assert!(render(&e, 20, 4)[1].contains("empty"));
    }

    #[test]
    fn tag_terms_filter_items_with_tags() {
        let mut p = ListPane::default();
        let tags = |t: &[&str]| t.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        p.set_tagged_lines(
            vec![
                "beta".into(),
                "alpha".into(),
                "gamma".into(),
                "alphabet".into(),
            ],
            vec![
                tags(&["rock"]),
                tags(&["rock", "live"]),
                tags(&[]),
                tags(&["jazz"]),
            ],
            None,
        );
        p.on_key(ch('/'));
        let typed = |p: &mut ListPane, q: &str| {
            p.clear_query();
            for c in q.chars() {
                p.on_key(ch(c));
            }
            p.shown().to_vec()
        };
        assert_eq!(typed(&mut p, "#rock"), [0, 1], "list order");
        assert_eq!(typed(&mut p, "#rock -#live"), [0]);
        assert_eq!(typed(&mut p, "-#rock"), [2, 3]);
        assert_eq!(typed(&mut p, "#rock|jazz alph"), [1, 3]);
        assert_eq!(typed(&mut p, "#rock alph"), [1]);
        assert_eq!(typed(&mut p, "#nope"), Vec::<usize>::new());
        assert_eq!(typed(&mut p, "#rock|"), [0, 1, 2, 3], "incomplete: ignored");
        // Hint, and marks on the text part only.
        typed(&mut p, "#ro");
        assert_eq!(p.tag_hint(), ["rock"]);
        typed(&mut p, "#rock bet");
        assert!(p.tag_hint().is_empty());
        let r = render(&p, 40, 4);
        assert!(r[1].starts_with("beta"), "{r:?}");
        // Without item tags, `#` is plain text.
        let mut q = pane(&["#rock", "x"]);
        q.on_key(ch('/'));
        for c in "#rock".chars() {
            q.on_key(ch(c));
        }
        assert_eq!(q.shown(), [0]);
        assert!(q.tag_hint().is_empty());
    }

    #[test]
    fn draws_the_tag_hint_while_it_fits() {
        let mut p = ListPane::default();
        p.set_tagged_lines(
            vec!["a".into(), "b".into()],
            vec![vec!["rock".into()], vec!["rockabilly".into()]],
            None,
        );
        p.on_key(ch('/'));
        for c in "#r".chars() {
            p.on_key(ch(c));
        }
        let r = render(&p, 40, 3);
        assert!(r[0].contains("#rock #rockabilly"), "{r:?}");
        let r = render(&p, 22, 3);
        assert!(
            r[0].contains("#rock ") && !r[0].contains("#rockabilly"),
            "{r:?}"
        );
    }

    #[test]
    fn selection_marks_shown_items_and_survives_the_filter() {
        let mut p = ListPane::selectable();
        p.set_lines(
            ["alpha", "beta", "gamma", "delta"]
                .map(String::from)
                .to_vec(),
            None,
        );
        let ins = key(KeyCode::Insert);
        assert_eq!(p.on_key(ins), ListKey::Moved);
        assert_eq!((p.marked(), p.selected_item()), (vec![0], Some(1)));
        p.on_key(ch('G'));
        p.on_key(ins);
        p.on_key(ins);
        assert_eq!(
            p.marked(),
            [0],
            "toggled back; the cursor stays on the last row"
        );
        // `*`: some unmarked → all shown; all marked → none.
        p.on_key(ch('*'));
        assert_eq!(p.marked(), [0, 1, 2, 3]);
        p.on_key(ch('*'));
        assert!(p.marked().is_empty());
        // Over a filter: only shown rows change; hidden marks stay.
        p.set_marked([2]);
        p.on_key(ch('/'));
        for c in "ta".chars() {
            p.on_key(ch(c));
        }
        assert_eq!(p.shown().len(), 2, "beta, delta");
        assert_eq!(p.on_key(ch('*')), ListKey::Moved);
        assert_eq!(p.query(), "ta*", "on the filter row `*` is text");
        p.on_key(key(KeyCode::Backspace));
        p.on_key(key(KeyCode::Down));
        p.on_key(ch('*'));
        assert_eq!(p.marked(), [1, 2, 3]);
        p.on_key(ch('*'));
        assert_eq!(p.marked(), [2], "the hidden mark stays");
        let r = render(&p, 30, 4);
        assert!(r[0].contains("1 selected · 2/4"), "{r:?}");
        // Marks past the end go with the lines; clear.
        p.set_lines(vec!["x".into(), "y".into()], None);
        assert!(p.marked().is_empty());
        p.set_marked([0, 1, 5]);
        assert_eq!(p.marked(), [0, 1]);
        p.clear_marked();
        assert!(p.marked().is_empty());
        // Not selectable: Ins and `*` are the owner's.
        let mut q = pane(&["a"]);
        assert_eq!(q.on_key(ins), ListKey::Ignored);
        assert_eq!(q.on_key(ch('*')), ListKey::Ignored);
    }

    fn draw_with_theme(p: &ListPane, theme: &Theme, focused: bool, w: u16, h: u16) -> Buffer {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let hits = Hits::default();
        t.draw(|f| {
            p.draw(
                f,
                f.area(),
                &hits,
                ListId::Logs,
                focused,
                "",
                theme,
                |i, _| Line::raw(p.lines[i].clone()),
            )
        })
        .unwrap();
        t.backend().buffer().clone()
    }

    #[test]
    fn marked_rows_are_highlight_bold_under_the_cursor() {
        let mut p = ListPane::selectable();
        p.set_lines(vec!["a".into(), "b".into()], None);
        p.set_marked([0, 1]);
        let theme = Theme::default();
        let buf = draw_with_theme(&p, &theme, true, 10, 3);
        let highlight = theme.palette.highlight.fg;
        assert_eq!(highlight, Some(Color::Yellow), "terminal: yellow");
        let marked = buf[(0, 2)].style();
        assert_eq!(marked.fg, highlight);
        assert!(marked.add_modifier.contains(Modifier::BOLD));
        let cursor = buf[(0, 1)].style();
        assert!(cursor.add_modifier.contains(Modifier::REVERSED));
        assert_eq!(cursor.fg, highlight);
    }

    #[test]
    fn filled_rows_are_zebra_and_the_cursor_follows_the_focus() {
        let mut p = ListPane::selectable();
        p.set_lines(vec!["a".into(), "b".into(), "c".into()], None);
        let pal = &crate::theme::GRAPHITE;
        let theme = Theme {
            style: crate::theme::UiStyle::Filled,
            palette: pal,
        };
        // The cursor is on row 1 (item 0): items 1 and 2 show the zebra.
        let buf = draw_with_theme(&p, &theme, true, 10, 5);
        assert_eq!(buf[(5, 1)].bg, pal.cursor.bg.unwrap());
        assert_eq!(buf[(5, 2)].bg, pal.surface_alt.bg.unwrap());
        assert_eq!(
            buf[(5, 3)].bg,
            Color::Reset,
            "even rows: the panel's surface"
        );
        let buf = draw_with_theme(&p, &theme, false, 10, 5);
        assert_eq!(buf[(5, 1)].bg, pal.cursor_inactive.bg.unwrap());
        // Classic paints no zebra.
        let buf = draw_with_theme(&p, &Theme::default(), true, 10, 5);
        assert_eq!(buf[(5, 2)].bg, Color::Reset);
    }

    #[test]
    fn highlights_spans() {
        let hl = Theme::default().palette.highlight;
        let s = highlighted("abc", &[1], Style::new(), hl);
        let texts: Vec<_> = s.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(texts, ["a", "b", "c"]);
        assert_eq!(s[1].style.fg, Some(Color::Yellow));
        let s = highlighted_parts(
            &[("ab", Style::new()), ("cd", Style::new().dim())],
            &[0, 3],
            hl,
        );
        let texts: Vec<_> = s.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(texts, ["a", "b", "c", "d"]);
        assert_eq!(s[3].style.fg, Some(Color::Yellow));
        assert!(
            s[3].style
                .add_modifier
                .contains(Modifier::DIM | Modifier::BOLD)
        );
    }

    #[test]
    fn search_mode_submits_the_query_without_filtering() {
        let mut p = ListPane::search();
        assert!(p.on_filter(), "starts on the search field");
        for c in "zzz".chars() {
            assert_eq!(p.on_key(ch(c)), ListKey::Moved);
        }
        assert_eq!(p.on_key(key(KeyCode::Enter)), ListKey::Submit);
        assert!(!p.on_filter());
        assert_eq!(p.query(), "zzz");
        // Results that don't match the query are all shown, in order, unmarked.
        p.set_lines(vec!["a".into(), "b".into()], None);
        assert_eq!(p.shown(), [0, 1]);
        assert!(!p.is_filtered());
        assert_eq!(p.selected_item(), Some(0));
        let r = render(&p, 20, 4);
        assert!(r[0].contains("zzz") && !r[0].contains("2/2"), "{r:?}");
    }

    #[test]
    fn filter_row_click_area_only_while_off_the_row() {
        let draw = |p: &ListPane| {
            let mut t = Terminal::new(TestBackend::new(20, 4)).unwrap();
            let hits = Hits::default();
            t.draw(|f| {
                p.draw(
                    f,
                    f.area(),
                    &hits,
                    ListId::Logs,
                    true,
                    "",
                    &Theme::default(),
                    |_, _| Line::raw("x"),
                )
            })
            .unwrap();
            crate::mouse::action(
                &hits,
                0,
                None,
                crossterm::event::MouseEvent {
                    kind: crossterm::event::MouseEventKind::Down(
                        crossterm::event::MouseButton::Left,
                    ),
                    column: 5,
                    row: 0,
                    modifiers: KeyModifiers::NONE,
                },
            )
        };
        let mut p = pane(&["a", "b"]);
        assert!(draw(&p).is_some(), "a click goes to the filter row");
        p.on_key(ch('/'));
        assert_eq!(draw(&p), None, "on the row: no `/` typed");
    }
}
