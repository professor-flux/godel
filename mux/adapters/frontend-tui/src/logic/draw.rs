//! The frontend's `draw`: the model as the user's terminal shows it.

use mux::Area;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use wire::Path;
use workspaces::Code;

use super::model::{Mode, Model, Pane, PaneState, Picking};

/// The actions and their keys, as `step` binds them.
const MENU: &str = "o open  c close  t next tab  n next pane  s start  r run  e end  q quit";

/// Draws the model: the tab line, each drawn process's screen in its area, the
/// foot line, and the cursor of the process in focus.
pub fn draw(model: &Model, frame: &mut Frame) {
    let screen = frame.area();
    let mut cursor = None;
    let buf = frame.buffer_mut();
    tab_line(model, buf, screen);
    let layout = model.layout();
    for (path, area) in layout.iter().flat_map(|l| &l.drawn) {
        let Some(pane) = model.pane(path) else {
            continue;
        };
        pane_cells(pane, area, buf);
        mark(model, path, pane, area, buf);
        if model.focus() == Some(path) {
            cursor = pane_cursor(pane, area);
        }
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

/// The tabs, the one shown in brackets and reversed.
fn tab_line(model: &Model, buf: &mut Buffer, screen: Rect) {
    let mut x = 0;
    for tab in model.view().tabs() {
        let shown = model.shown() == Some(tab);
        let text = if shown {
            format!("[{tab}] ")
        } else {
            format!(" {tab}  ")
        };
        let style = if shown {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        put(buf, screen, x, 0, &text, style);
        x = x.saturating_add(width(&text));
    }
}

/// A process's screen, cell by cell, in its area: cut where the screen is
/// larger, blank where it is smaller.
fn pane_cells(pane: &Pane, area: &Area, buf: &mut Buffer) {
    let screen = pane.parser.screen();
    for row in 0..area.rows.get() {
        for col in 0..area.cols.get() {
            let pos = Position::new(area.col + col, area.row + row);
            let Some(out) = buf.cell_mut(pos) else {
                continue;
            };
            match screen.cell(row, col) {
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
                None => {
                    out.set_symbol(" ");
                    out.set_style(Style::reset());
                }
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

/// A saved pane's command, and the pane's mark in its top-right cell run.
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
    (row < area.rows.get() && col < area.cols.get()).then(|| (area.col + col, area.row + row))
}

/// The foot line: what the mode asks, or the last error. Returns where the
/// cursor goes when the user is typing a line.
fn foot_line(model: &Model, buf: &mut Buffer, screen: Rect) -> Option<(u16, u16)> {
    let y = screen.height.checked_sub(1)?;
    let plain = Style::new();
    let reversed = Style::new().add_modifier(Modifier::REVERSED);
    match model.mode() {
        Mode::Work => {
            if let Some(error) = model.error() {
                put(buf, screen, 0, y, error, Style::new().fg(Color::Red));
            }
        }
        Mode::Prefix => put(buf, screen, 0, y, MENU, reversed),
        Mode::Pick(what, list, at) => {
            let label = match what {
                Picking::Open => "open: ",
                Picking::Start => "start in: ",
            };
            let item = |i: usize, path: &Path| {
                if i == *at {
                    format!("[{path}] ")
                } else {
                    format!(" {path}  ")
                }
            };
            let all: String = list.iter().enumerate().map(|(i, p)| item(i, p)).collect();
            // A list too long for the line starts at the pick.
            let text = if width(label).saturating_add(width(&all)) <= screen.width {
                all
            } else {
                list.iter()
                    .enumerate()
                    .skip(*at)
                    .map(|(i, p)| item(i, p))
                    .collect()
            };
            put(buf, screen, 0, y, label, plain);
            put(buf, screen, width(label), y, &text, plain);
        }
        Mode::Line(workspace, text) => {
            let label = format!("start in {workspace}: ");
            put(buf, screen, 0, y, &label, plain);
            put(buf, screen, width(&label), y, text, plain);
            return Some((width(&label).saturating_add(width(text)), y));
        }
        Mode::Confirm(list) => {
            let paths: Vec<String> = list.iter().map(ToString::to_string).collect();
            let text = format!(
                "end {}? y ends them, any other key cancels",
                paths.join(" ")
            );
            put(buf, screen, 0, y, &text, reversed);
        }
    }
    None
}
