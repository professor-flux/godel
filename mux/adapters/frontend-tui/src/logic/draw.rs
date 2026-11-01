//! The frontend's `draw`: the model as the user's terminal shows it.

use mux::Area;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, StatefulWidget, Tabs, Widget};
use tui_tree_widget::{Tree, TreeItem, TreeState};
use wire::Path;
use workspaces::{Code, Kind};

use super::model::{Field, Mode, Model, Pane, PaneState};

/// A key and what it does.
type Keys = &'static [(&'static str, &'static str)];

/// The keys of each mode, as `step` binds them.
const WORK_KEYS: Keys = &[("Ctrl+Space", "actions")];
const PREFIX_KEYS: Keys = &[
    ("a", "session"),
    ("s", "process"),
    ("p", "panel"),
    ("f", "fold"),
    ("c", "close"),
    ("t", "tab"),
    ("n", "pane"),
    ("m", "arrange"),
    ("r", "run"),
    ("e", "end"),
    ("q", "quit"),
];
const PANEL_KEYS: Keys = &[
    ("\u{2191}\u{2193}", "move"),
    ("Enter", "open"),
    ("Space", "fold"),
    ("e", "end"),
    ("Esc", "leave"),
];
const ARRANGE_KEYS: Keys = &[
    ("arrows", "move it"),
    ("h", "hide it"),
    ("f", "float it, or tile it again"),
    ("d", "this tab back to its default"),
    ("Esc", "done"),
];
const LINE_KEYS: Keys = &[("Enter", "ok"), ("Esc", "cancel")];
const CONFIRM_KEYS: Keys = &[("y", "end"), ("other", "cancels")];
/// What a tab that draws nothing says.
const EMPTY: &str = "Ctrl+Space, then: a new session, s new process";
/// A session's mark in the panel.
const SESSION: &str = "\u{25c6} ";
/// The colour of godel's own lines and keys: one of the terminal's own.
const QUIET: Color = Color::DarkGray;
const ACCENT: Color = Color::Cyan;

/// Draws the model: the panel, the tab line, each drawn process's screen in
/// its area, with the floating ones over the tiled and the one in focus over
/// the rest, each in its border, the foot bar, and the cursor of the process in
/// focus.
pub fn draw(model: &Model, frame: &mut Frame) {
    let screen = frame.area();
    if screen.is_empty() {
        return;
    }
    let mut cursor = None;
    let buf = frame.buffer_mut();
    tab_line(model, buf, screen);
    panel(model, buf);
    let layout = model.layout();
    if layout.as_ref().is_none_or(|l| l.drawn.is_empty()) {
        let area = model.area();
        let bounds = Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
        let text = match model.hidden().len() {
            0 => EMPTY.to_string(),
            n => format!("{n} hidden: Ctrl+Space, p, then Enter on one"),
        };
        put(buf, bounds, 1, 0, &text, Style::new().fg(ACCENT));
    }
    let (tiled, floating) = layout.as_ref().map_or((&[][..], &[][..]), |l| {
        l.drawn.split_at(l.drawn.len().saturating_sub(l.floating))
    });
    for (path, area) in tiled {
        cursor = process(model, path, area, buf).or(cursor);
    }
    // A float covers a tiled cursor as it covers the cell.
    cursor = cursor.filter(|(x, y)| {
        let at = Position::new(*x, *y);
        !floating
            .iter()
            .any(|(_, area)| float_frame(model, area).0.contains(at))
    });
    let mut stacked: Vec<_> = floating.iter().collect();
    // Stable, so the rest stay in their order.
    stacked.sort_by_key(|(path, _)| model.focus() == Some(path));
    for (path, area) in stacked {
        cursor = process(model, path, area, buf).or(cursor);
        border(model, path, area, buf);
    }
    if let Some(left) = layout.map(|l| l.left).filter(|n| *n > 0) {
        let text = format!("+{left} not shown ");
        let x = screen.width.saturating_sub(width(&text));
        put(
            buf,
            screen,
            x,
            0,
            &text,
            Style::new().add_modifier(Modifier::REVERSED),
        );
    }
    if let Some(line_cursor) = foot_line(model, buf, screen) {
        cursor = Some(line_cursor);
    }
    if let Some((x, y)) = cursor
        && x < screen.width
        && y < screen.height
    {
        frame.set_cursor_position(Position::new(x, y));
    }
}

/// A drawn process's screen and mark, and its cursor if it is in focus.
fn process(model: &Model, path: &Path, area: &Area, buf: &mut Buffer) -> Option<(u16, u16)> {
    let pane = model.pane(path)?;
    pane_cells(pane, area, buf);
    mark(model, path, pane, area, buf);
    pane_cursor(pane, area).filter(|_| model.focus() == Some(path))
}

/// What the float with inside `area` covers, and the sides of it that are
/// border: each the tab has room for, which is all four in a tab of 3 by 3 or
/// more.
fn float_frame(model: &Model, area: &Area) -> (Rect, Borders) {
    let tab = model.area();
    let top = area.row > tab.row;
    let left = area.col > tab.col;
    let bottom = area.row + area.rows.get() < tab.row + tab.rows.get();
    let right = area.col + area.cols.get() < tab.col + tab.cols.get();
    let sides = [
        (top, Borders::TOP),
        (left, Borders::LEFT),
        (bottom, Borders::BOTTOM),
        (right, Borders::RIGHT),
    ];
    let borders = sides
        .into_iter()
        .filter(|(room, _)| *room)
        .fold(Borders::NONE, |borders, (_, side)| borders | side);
    let frame = Rect::new(
        area.col - u16::from(left),
        area.row - u16::from(top),
        area.cols.get() + u16::from(left) + u16::from(right),
        area.rows.get() + u16::from(top) + u16::from(bottom),
    );
    (frame, borders)
}

/// The border of the float with inside `area`. A wide character the border
/// cuts draws blank, as at a pane's edge.
fn border(model: &Model, path: &Path, area: &Area, buf: &mut Buffer) {
    let (frame, borders) = float_frame(model, area);
    let colour = if model.focus() == Some(path) {
        ACCENT
    } else {
        QUIET
    };
    Block::new()
        .borders(borders)
        .border_style(Style::reset().fg(colour))
        .render(frame, buf);
    for y in frame.rows().map(|row| row.y) {
        let before = frame.x.checked_sub(1).map(|x| Position::new(x, y));
        if let Some(cell) = before.and_then(|pos| buf.cell_mut(pos))
            && width(cell.symbol()) > 1
        {
            cell.set_symbol(" ");
        }
        if let Some(cell) = buf.cell_mut(Position::new(frame.right(), y))
            && cell.symbol().is_empty()
        {
            cell.set_symbol(" ");
        }
    }
}

fn width(text: &str) -> u16 {
    u16::try_from(Line::from(text).width()).unwrap_or(u16::MAX)
}

/// Writes `text` at (`x`, `y`), cut at the edge of `bounds`.
fn put(buf: &mut Buffer, bounds: Rect, x: u16, y: u16, text: &str, style: Style) {
    if y >= bounds.height || x >= bounds.width {
        return;
    }
    let room = usize::from(bounds.width - x);
    buf.set_stringn(bounds.x + x, bounds.y + y, text, room, style);
}

/// The tabs, the one shown reversed.
fn tab_line(model: &Model, buf: &mut Buffer, screen: Rect) {
    if screen.height == 0 {
        return;
    }
    let tabs = model.tabs();
    let shown = tabs.iter().position(|t| Some(*t) == model.shown());
    Tabs::new(tabs.iter().map(ToString::to_string))
        .select(shown)
        .divider(" ")
        .style(Style::new().fg(QUIET))
        .highlight_style(Style::new().fg(ACCENT).add_modifier(Modifier::REVERSED))
        .render(Rect::new(0, 0, screen.width, 1), buf);
}

/// The ids of `path` and the rows above it, as the tree widget names a row.
fn row_id(path: &Path) -> Vec<String> {
    let mut id = vec![path.to_string()];
    let mut at = path.clone();
    while !at.is_root() {
        at = at.parent();
        id.insert(0, at.to_string());
    }
    id
}

/// The panel's item of `path`, with what the tree holds under it.
fn item(model: &Model, path: &Path) -> TreeItem<'static, String> {
    let name = path.segments().last().map_or("/", |s| s.as_str());
    let session = model
        .tree()
        .get(path)
        .is_some_and(|p| p.kind == Kind::Session);
    let text = if session {
        format!("{SESSION}{name}")
    } else {
        name.to_string()
    };
    let style = if model.is_hidden(path) {
        Style::new().fg(QUIET)
    } else {
        Style::new()
    };
    let text = Line::styled(text, style);
    let children = model
        .children(path)
        .into_iter()
        .map(|child| item(model, child))
        .collect();
    // Paths are unique, so the ids of a row's children are.
    TreeItem::new(path.to_string(), text.clone(), children)
        .unwrap_or_else(|_| TreeItem::new_leaf(path.to_string(), text))
}

/// The panel: the tree, with the row selected, or else the tab shown, marked.
fn panel(model: &Model, buf: &mut Buffer) {
    let width = model.panel_width();
    if width == 0 {
        return;
    }
    let area = model.area();
    let rect = Rect::new(0, area.row, width, area.rows.get());
    let rows = model.rows();
    let marked = if *model.mode() == Mode::InPanel {
        rows.get(model.panel().selected)
    } else {
        model.shown()
    };
    let mut state = TreeState::default();
    for row in &rows {
        if !model.panel().folded.contains(row) {
            state.open(row_id(row));
        }
    }
    if let Some(row) = marked {
        state.select(row_id(row));
    }
    let items = [item(model, &Path::root())];
    if let Ok(tree) = Tree::new(&items) {
        let tree = tree
            .block(
                Block::new()
                    .borders(Borders::RIGHT)
                    .border_style(Style::new().fg(QUIET)),
            )
            .node_closed_symbol("+ ")
            .node_open_symbol("- ")
            .node_no_children_symbol("  ")
            .highlight_style(Style::new().fg(ACCENT).add_modifier(Modifier::REVERSED));
        StatefulWidget::render(tree, rect, buf, &mut state);
    }
}

/// The row of a pane its screen starts on: a marked pane keeps its first row
/// for the mark, so the mark covers none of the process's cells.
fn screen_top(pane: &Pane) -> u16 {
    u16::from(pane.state != PaneState::Live)
}

/// A process's screen, cell by cell, in its area: cut where the screen is
/// larger, blank where it is smaller.
fn pane_cells(pane: &Pane, area: &Area, buf: &mut Buffer) {
    let screen = pane.parser.screen();
    let top = screen_top(pane);
    for row in 0..area.rows.get() {
        for col in 0..area.cols.get() {
            let pos = Position::new(area.col + col, area.row + row);
            let Some(out) = buf.cell_mut(pos) else {
                continue;
            };
            // A float lies over cells already drawn, and a style only adds
            // to the attributes of the cell it is set on.
            out.reset();
            match row.checked_sub(top).and_then(|r| screen.cell(r, col)) {
                Some(cell) if cell.is_wide_continuation() => {
                    out.set_symbol("");
                }
                Some(cell) => {
                    let text = cell.contents();
                    // A wide character the edge cuts would spill into the
                    // next pane's first column.
                    let cut = cell.is_wide() && col + 1 == area.cols.get();
                    out.set_symbol(if text.is_empty() || cut { " " } else { text });
                    out.set_style(cell_style(cell));
                }
                None => {}
            }
        }
    }
}

fn cell_style(cell: &vt100::Cell) -> Style {
    let mut style = Style::new()
        .fg(color(cell.fgcolor()))
        .bg(color(cell.bgcolor()));
    for (on, modifier) in [
        (cell.bold(), Modifier::BOLD),
        (cell.dim(), Modifier::DIM),
        (cell.italic(), Modifier::ITALIC),
        (cell.underline(), Modifier::UNDERLINED),
        (cell.inverse(), Modifier::REVERSED),
    ] {
        if on {
            style = style.add_modifier(modifier);
        }
    }
    style
}

fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// A saved pane's command, and the pane's mark at the right of its first row.
fn mark(model: &Model, path: &Path, pane: &Pane, area: &Area, buf: &mut Buffer) {
    let bounds = Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
    let text = match pane.state {
        PaneState::Live => return,
        PaneState::Stale => " out of date ".to_string(),
        PaneState::Exited(Code::Exit(n)) => format!(" exited {n} "),
        PaneState::Exited(Code::Signal(n)) => format!(" signal {n} "),
        PaneState::Saved => {
            if let Some(process) = model.tree().get(path) {
                let mut words = vec![process.command.program()];
                words.extend(process.command.args().iter().map(String::as_str));
                let command = words.join(" ");
                put(buf, bounds, 0, 0, &command, Style::new());
            }
            " saved ".to_string()
        }
    };
    let x = bounds.width.saturating_sub(width(&text));
    put(
        buf,
        bounds,
        x,
        0,
        &text,
        Style::new().add_modifier(Modifier::REVERSED),
    );
}

/// Where the process's own cursor is on the terminal, when its screen shows one.
fn pane_cursor(pane: &Pane, area: &Area) -> Option<(u16, u16)> {
    let screen = pane.parser.screen();
    if screen.hide_cursor() || !matches!(pane.state, PaneState::Live | PaneState::Stale) {
        return None;
    }
    let (row, col) = screen.cursor_position();
    let row = row + screen_top(pane);
    (row < area.rows.get() && col < area.cols.get()).then(|| (area.col + col, area.row + row))
}

/// The foot bar: what the mode asks or the last error at the left, the keys
/// the mode accepts at the right, which win when there is not room for both.
/// Returns where the cursor goes when the user is typing a line.
fn foot_line(model: &Model, buf: &mut Buffer, screen: Rect) -> Option<(u16, u16)> {
    let y = screen.height.checked_sub(1)?;
    let (keys, left, typed) = match model.mode() {
        Mode::Work => (WORK_KEYS, String::new(), None),
        Mode::Prefix => (PREFIX_KEYS, String::new(), None),
        Mode::InPanel => (PANEL_KEYS, String::new(), None),
        Mode::Arrange => (ARRANGE_KEYS, String::new(), None),
        Mode::Line(field, text) => {
            let label = match field {
                Field::Process(tab) => format!("start in {tab}: "),
                Field::SessionName => "session name: ".to_string(),
                Field::SessionFolder(name) => format!("folder of {name}: "),
            };
            (LINE_KEYS, label, Some(text.as_str()))
        }
        Mode::Confirm(list) => {
            let text = match list.as_slice() {
                [] => "end nothing? ".to_string(),
                [one] => format!("end {one}? "),
                [first, rest @ ..] => format!("end {first} and {} below it? ", rest.len()),
            };
            (CONFIRM_KEYS, text, None)
        }
    };
    // An error outranks the words, which give way first.
    let error = model.error().filter(|_| typed.is_none() && left.is_empty());
    let room = screen.width.saturating_sub(error.map_or(0, width));
    let keys = key_line(keys, room);
    let wide = u16::try_from(keys.width()).unwrap_or(u16::MAX);
    let x = screen.width.saturating_sub(wide);
    let plain = Style::new();
    match error {
        Some(error) => put(buf, screen, 0, y, error, Style::new().fg(Color::Red)),
        None => put(buf, screen, 0, y, &left, plain),
    }
    // A line too long for the room shows its end, where the cursor is.
    let typed = typed.map(|text| {
        let room = usize::from(x.saturating_sub(width(&left)).saturating_sub(1));
        let skip = text.chars().count().saturating_sub(room);
        let shown: String = text.chars().skip(skip).collect();
        put(buf, screen, width(&left), y, &shown, plain);
        shown
    });
    keys.render(Rect::new(x, y, screen.width - x, 1), buf);
    typed.map(|text| (width(&left).saturating_add(width(&text)), y))
}

/// The keys as they fit in `room`, in order: every key, and what it does for
/// as many of the leading keys as there is room for.
fn key_line(keys: Keys, room: u16) -> Line<'static> {
    let key = |key: &str| Span::styled(format!(" {key}"), Style::new().fg(ACCENT));
    let does = |does: &str| Span::styled(format!(" {does}"), Style::new().fg(QUIET));
    let alone: usize = keys.iter().map(|(k, _)| key(k).width()).sum();
    let left = usize::from(room).saturating_sub(alone);
    let worded = keys
        .iter()
        .scan(0, |words, (_, what)| {
            *words += does(what).width();
            Some(*words)
        })
        .take_while(|words| *words <= left)
        .count();
    keys.iter()
        .enumerate()
        .flat_map(|(at, (k, what))| {
            let words = (at < worded).then(|| does(what));
            std::iter::once(key(k)).chain(words)
        })
        .collect()
}
