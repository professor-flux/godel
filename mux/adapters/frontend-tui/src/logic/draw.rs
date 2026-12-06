//! The frontend's `draw`: the model as the user's terminal shows it.

use mux::{Activity, Area};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Widget};
use wire::Path;
use workspaces::Code;

use super::chrome::{
    FORM_LABEL, FormRow, MENU_ITEMS, NOTHING_MATCHES, OLDER, PaletteRow, PanelLine, Placed, Press,
    agent_spans, agent_text, can_run, command_name, command_of, cut, detail_at, float_frame,
    fold_mark, foot, foot_error, foot_note, foot_toast, form_rect, form_rows, form_text_x,
    guide_items, guide_rect, guide_text, guide_titles, help_lines, help_rect, intake_note,
    key_name, marked_row, menu_error_row, menu_rect, menu_rows, not_shown, palette_rect,
    palette_rows, panel_rows, place_row, ribbons, row_text, screen_top, summary_text, tab_label,
    tabs, view_label, width,
};
use super::chrome::{card_lines, card_rect, card_text};
use super::form::{Form, FormField, FormKind, folder_choices, folder_missing, picked_row};
use super::menu::menu_items;
use super::model::{Field, Mode, Model, Pane, PaneState, Selection};
use super::palette::{Entry, Palette, PaletteKind, entries, picked_row as palette_pick};

/// The mark of the inbox's row selected.
const SELECTED: &str = "\u{25b8}";

/// What a tab that draws nothing says: `/`, and a project or session.
/// The line between tiled panes and at the panel's edge.
const UPRIGHT: &str = "\u{2502}";
/// The colour of godel's own lines and keys: one of the terminal's own.
const QUIET: Color = Color::DarkGray;
const ACCENT: Color = Color::Cyan;
/// The background of a panel row that just changed.
const FLASH: Color = QUIET;
/// A ribbon on the tab line and the foot: its bright part, the rest, and a key
/// on the rest.
const BRIGHT: Style = Style::new()
    .fg(Color::Black)
    .bg(ACCENT)
    .add_modifier(Modifier::BOLD);
const RIBBON: Style = Style::new().fg(Color::White).bg(QUIET);
const RIBBON_KEY: Style = Style::new().fg(ACCENT).bg(QUIET);

/// The colour of an activity's glyph, which reads without it too.
fn tone(activity: Activity) -> Style {
    match activity {
        Activity::Waiting => Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
        Activity::Failed => Style::new().fg(Color::Red),
        Activity::Done => Style::new().fg(Color::Green),
        Activity::Working => Style::new().fg(Color::Yellow),
        Activity::Idle => Style::new().fg(QUIET),
    }
}

/// Colours the glyph at (`x`, `y`) by `activity`, on the cell's own
/// background: a tab's ribbon.
fn tint(buf: &mut Buffer, x: u16, y: u16, activity: Activity) {
    if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
        cell.set_style(tone(activity));
    }
}

/// An activity's glyph standing apart from what it lies in, a reversed panel
/// row or a process's own colours: in its colour on the terminal's own
/// background, and no other attribute, so it reads on any of them.
fn apart(activity: Activity) -> Style {
    Style::reset().patch(tone(activity))
}

/// Draws the model: the panel, the tab line, each drawn process's screen in
/// its area, the lines between the tiled, with the floating ones over the
/// tiled and the one in focus over the rest, each in its border, the foot bar,
/// and, while keys reach it, the cursor of the process in focus.
pub fn draw(model: &Model, frame: &mut Frame) {
    let screen = frame.area();
    if screen.is_empty() {
        return;
    }
    let mut cursor = None;
    let buf = frame.buffer_mut();
    tab_line(model, buf, screen);
    panel(model, buf);
    // The inbox screen lies over the panes, which it does not draw.
    let layout = if model.inbox_shown() {
        inbox_screen(model, buf);
        None
    } else {
        model.layout()
    };
    if !model.inbox_shown() && layout.as_ref().is_none_or(|l| l.drawn.is_empty()) {
        let area = model.area();
        let bounds = Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
        let text = match model.hidden().len() {
            0 if !card_rect(model).is_empty() => String::new(),
            // With no room for the card, its first line on one.
            0 => card_text(model)
                .and_then(|(_, lines)| lines.first())
                .map_or_else(String::new, |(words, _, key)| {
                    format!("Ctrl+Space, then {}: {words}", key_name(*key))
                }),
            n if model.panel_width() > 0 => format!("{n} hidden: click one in the panel"),
            n => format!("{n} hidden: press Ctrl+Space, then p, to find them"),
        };
        put(buf, bounds, 1, 0, &text, Style::new().fg(ACCENT));
        card(model, buf);
    }
    let (tiled, floating) = layout.as_ref().map_or((&[][..], &[][..]), |l| {
        l.drawn.split_at(l.drawn.len().saturating_sub(l.floating))
    });
    for (path, area) in tiled {
        cursor = process(model, path, area, buf).or(cursor);
    }
    dividers(model, tiled, buf);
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
    if let Some((text, x)) = not_shown(model) {
        let style = Style::new().add_modifier(Modifier::REVERSED);
        put(buf, screen, x, 0, &text, style);
    }
    let takes_keys = matches!(
        model.mode(),
        Mode::Work | Mode::Line(..) | Mode::Form(_) | Mode::Palette(_)
    );
    let line_cursor = foot_line(model, buf, screen);
    if matches!(model.mode(), Mode::Line(..)) {
        cursor = line_cursor;
    }
    if let Some(form) = model.form() {
        cursor = form_box(model, form, buf);
    }
    if let Some(open) = model.palette() {
        cursor = palette_box(model, open, buf);
    }
    if let Mode::Help { scroll } = model.mode() {
        help_box(model, *scroll, buf);
    }
    guide(model, buf);
    menu_box(model, buf);
    if let Some((x, y)) = cursor.filter(|_| takes_keys)
        && x < screen.width
        && y < screen.height
    {
        frame.set_cursor_position(Position::new(x, y));
    }
}

/// What the folder field says while it is at hand and nothing is typed.
const FOLDER_PLACEHOLDER: &str = "type to filter, or a path";
/// The keys a form's box names on its bottom border.
const SESSION_FORM_FOOT: &str = " \u{23ce} start \u{b7} Tab next field \u{b7} Esc ";
const PROJECT_FORM_FOOT: &str =
    " \u{23ce} make \u{b7} \u{2191}\u{2193} pick \u{b7} Tab next field \u{b7} Esc ";

/// The form's box, over whatever it covers: its title and keys on its
/// border, a row for each field, the field at hand bold in the accent
/// colour, the agent picked reversed, one not found dim and said so, the
/// folders listed under the folder field while it is at hand, the one picked
/// reversed, a folder not there red, and the form's reason red above its
/// foot. Returns where the cursor goes: at the end of the text field at hand.
fn form_box(model: &Model, form: &Form, buf: &mut Buffer) -> Option<(u16, u16)> {
    let rect = form_rect(model);
    if rect.is_empty() {
        return None;
    }
    let title = match &form.kind {
        FormKind::Session(project) => format!(" new session in {} ", model.label_of(project)),
        FormKind::Project => " new project ".to_string(),
    };
    let keys = match &form.kind {
        FormKind::Session(_) => SESSION_FORM_FOOT,
        FormKind::Project => PROJECT_FORM_FOOT,
    };
    let inner = boxed(buf, rect, Some(&title), keys);
    let x = form_text_x(model);
    let room = |from: u16| inner.right().saturating_sub(from);
    let quiet = Style::new().fg(QUIET);
    let red = Style::new().fg(Color::Red);
    let label = |buf: &mut Buffer, y: u16, field: FormField, text: &str| {
        let style = if form.at == field {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        let from = inner.x + 1;
        let text = cut(text, room(from).min(FORM_LABEL));
        buf.set_stringn(from, y, text, usize::from(room(from)), style);
    };
    // Text at the field's column, cut at the box's inside, and a hint at its
    // right while there is room for both with a blank between; gives the
    // column after the text.
    let field_text = |buf: &mut Buffer, y: u16, text: &str, style: Style, hint: Option<&str>| {
        let hint_cols = hint.map_or(0, |h| width(h) + 1);
        let shown = cut(text, room(x).saturating_sub(hint_cols));
        buf.set_stringn(x, y, &shown, usize::from(room(x)), style);
        if let Some(hint) = hint
            && width(hint) < room(x)
        {
            let at = inner.right().saturating_sub(width(hint) + 1);
            let tone = if style.fg == Some(Color::Red) {
                red
            } else {
                quiet
            };
            buf.set_stringn(at, y, hint, usize::from(room(at)), tone);
        }
        x.saturating_add(width(&shown))
    };
    let choices = folder_choices(model, form);
    let lit = picked_row(model, form);
    let picked = lit.and_then(|at| choices.get(at));
    let missing = folder_missing(model, form);
    let mut cursor = None;
    for (y, row) in form_rows(model) {
        match row {
            FormRow::Agents => {
                label(buf, y, FormField::Agent, "agent");
                for (agent, at, cols) in agent_spans(model) {
                    if at >= inner.right() {
                        break;
                    }
                    // One not found is dim, even the one the form holds when
                    // none is found, as it cannot be picked.
                    let style = if !model.agent_found(agent) {
                        Style::new().add_modifier(Modifier::DIM)
                    } else if agent == form.agent {
                        Style::new().add_modifier(Modifier::REVERSED)
                    } else {
                        Style::new()
                    };
                    let text = cut(&agent_text(model, agent), room(at).min(cols));
                    buf.set_stringn(at, y, text, usize::from(room(at)), style);
                }
            }
            FormRow::Field(FormField::Folder) => {
                label(buf, y, FormField::Folder, "folder");
                // At hand, the row is what filters the list under it, empty
                // until a key is typed; else it is the folder picked.
                let at_hand = form.at == FormField::Folder;
                let (text, hint) = match picked {
                    _ if at_hand && !form.folder_typed => (String::new(), None),
                    _ if at_hand => (form.folder.clone(), None),
                    Some(choice) => (model.tilde_text(&choice.path), choice.hint),
                    None => (form.folder.clone(), None),
                };
                let (style, hint) = if missing {
                    (red, Some("not found"))
                } else {
                    (Style::new(), hint)
                };
                let end = field_text(buf, y, &text, style, hint);
                if at_hand && !form.folder_typed {
                    let placeholder = cut(FOLDER_PLACEHOLDER, room(x));
                    buf.set_stringn(x, y, placeholder, usize::from(room(x)), quiet);
                }
                if at_hand {
                    cursor = Some((end, y));
                }
            }
            FormRow::Choice(at) => {
                let Some(choice) = choices.get(at) else {
                    continue;
                };
                let style = if Some(at) == lit {
                    Style::new().add_modifier(Modifier::REVERSED)
                } else {
                    Style::new()
                };
                field_text(buf, y, &model.tilde_text(&choice.path), style, choice.hint);
            }
            FormRow::Field(FormField::Name) => {
                label(buf, y, FormField::Name, "name");
                let follows = form.kind == FormKind::Project && !form.named;
                let hint = follows.then_some("(from the folder)");
                let end = field_text(buf, y, &form.name, Style::new(), hint);
                if form.at == FormField::Name {
                    cursor = Some((end, y));
                }
            }
            FormRow::Field(FormField::Agent) => {}
            FormRow::Error => {
                let from = inner.x + 1;
                let text = cut(form.error.as_deref().unwrap_or_default(), room(from));
                buf.set_stringn(from, y, text, usize::from(room(from)), red);
            }
        }
    }
    cursor.filter(|(cx, _)| *cx < inner.right())
}

/// A box over the view, as every one is drawn: what it covers cleared, its
/// border in the accent colour, its title bold on the top border, its keys
/// quiet on the bottom one, all cut to the screen. Returns its inside.
fn boxed(buf: &mut Buffer, rect: Rect, title: Option<&str>, keys: &str) -> Rect {
    let rect = rect.intersection(*buf.area());
    Clear.render(rect, buf);
    let mut block = Block::bordered()
        .border_style(Style::new().fg(ACCENT))
        .title_bottom(Line::from(keys.to_string()).style(Style::new().fg(QUIET)));
    if let Some(title) = title {
        let bold = Style::new().add_modifier(Modifier::BOLD);
        block = block.title(Line::from(title.to_string()).style(bold));
    }
    block.render(rect, buf);
    rect.inner(Margin::new(1, 1))
}

/// The keys each palette's box names on its bottom border.
const GO_TO_FOOT: &str = " \u{23ce} go \u{b7} \u{2191}\u{2193} pick \u{b7} > commands \u{b7} Esc ";
const COMMANDS_FOOT: &str = " \u{23ce} run \u{b7} \u{2191}\u{2193} pick \u{b7} Esc ";

/// The palette's box: its filter, the cursor at its end, each row with the
/// pick reversed, a place's glyph in its state's colour and its age quiet
/// at the right, a command's key quiet at the right and the command dim
/// while it has nothing to act on, `nothing matches` quiet, and why Enter
/// did nothing red. Returns where the cursor goes.
fn palette_box(model: &Model, open: &Palette, buf: &mut Buffer) -> Option<(u16, u16)> {
    let rect = palette_rect(model);
    if rect.is_empty() {
        return None;
    }
    let (title, keys) = match open.kind {
        PaletteKind::GoTo => (" go to ", GO_TO_FOOT),
        PaletteKind::Commands => (" commands ", COMMANDS_FOOT),
    };
    let inner = boxed(buf, rect, Some(title), keys);
    let from = inner.x.saturating_add(1);
    let room = inner.right().saturating_sub(from);
    let rows = entries(model, open);
    let lit = palette_pick(model, open);
    let mut cursor = None;
    for (y, row) in palette_rows(model) {
        match row {
            PaletteRow::Query => {
                let shown = cut(&open.query, room.saturating_sub(1));
                buf.set_stringn(from, y, &shown, usize::from(room), Style::new());
                let end = from.saturating_add(width(&shown));
                cursor = (end < inner.right()).then_some((end, y));
            }
            PaletteRow::Empty => {
                let text = cut(NOTHING_MATCHES, room);
                buf.set_stringn(from, y, text, usize::from(room), Style::new().fg(QUIET));
            }
            PaletteRow::Error => {
                let text = cut(open.error.as_deref().unwrap_or_default(), room);
                let red = Style::new().fg(Color::Red);
                buf.set_stringn(from, y, text, usize::from(room), red);
            }
            PaletteRow::Entry(at) => {
                let Some(entry) = rows.get(at) else {
                    continue;
                };
                let picked = lit == Some(at);
                let (left, right, style, glyph) = match entry {
                    Entry::Place(path) => {
                        let (left, right) = place_row(model, path);
                        let glyph = model.activity(path).or_else(|| {
                            model
                                .is_project(path)
                                .then(|| model.rollup(path))
                                .flatten()
                                .map(|(a, _)| a)
                        });
                        (left, right, Style::new(), glyph)
                    }
                    Entry::Command(key) => {
                        let command = command_of(*key);
                        let name = command.map_or("", |c| command_name(model, c)).to_string();
                        let dim = command.is_some_and(|c| !can_run(model, c));
                        let style = if dim {
                            Style::new().add_modifier(Modifier::DIM)
                        } else {
                            Style::new()
                        };
                        (name, key_name(*key), style, None)
                    }
                };
                let style = if picked {
                    style.add_modifier(Modifier::REVERSED)
                } else {
                    style
                };
                if picked {
                    let blank = " ".repeat(usize::from(inner.width));
                    buf.set_stringn(inner.x, y, blank, usize::from(inner.width), style);
                }
                let beside = if right.is_empty() {
                    0
                } else {
                    width(&right) + 1
                };
                let left = cut(&left, room.saturating_sub(beside));
                buf.set_stringn(from, y, &left, usize::from(room), style);
                if let Some(activity) = glyph
                    && !picked
                    && room > 0
                {
                    tint(buf, from, y, activity);
                }
                if !right.is_empty() && width(&right) < room {
                    let at = inner.right().saturating_sub(width(&right) + 1);
                    let quiet = if picked {
                        style
                    } else {
                        Style::new().fg(QUIET)
                    };
                    buf.set_stringn(at, y, &right, usize::from(width(&right)), quiet);
                }
            }
        }
    }
    cursor
}

/// The key guide, while it shows: each group's title bold over its keys,
/// each key in the accent colour and its words plain, the key the arrows
/// are on reversed whole.
fn guide(model: &Model, buf: &mut Buffer) {
    let rect = guide_rect(model);
    if rect.is_empty() {
        return;
    }
    let inner = boxed(buf, rect, None, "");
    let bold = Style::new().add_modifier(Modifier::BOLD);
    for (group, x, y) in guide_titles(model) {
        put(buf, inner, x - inner.x, y - inner.y, group.title(), bold);
    }
    let lit = MENU_ITEMS.get(model.menu()).map(|item| item.press);
    for (cell, key) in guide_items(model) {
        let Some(command) = command_of(key) else {
            continue;
        };
        let on = lit == Some(Press::Action(key));
        let (key_text, words) = guide_text(model, command);
        let (key_style, words_style) = if on {
            let reversed = Style::new().add_modifier(Modifier::REVERSED);
            (reversed.fg(ACCENT), reversed)
        } else {
            (Style::new().fg(ACCENT), Style::new())
        };
        let (x, y) = (cell.x - inner.x, cell.y - inner.y);
        put(buf, inner, x, y, &key_text, key_style);
        put(buf, inner, x + width(&key_text), y, &words, words_style);
    }
}

/// The empty view's card: its title on its border, and each line's words
/// at its left and keys in the accent colour at its right.
fn card(model: &Model, buf: &mut Buffer) {
    let rect = card_rect(model);
    let Some((title, lines)) = card_text(model).filter(|_| !rect.is_empty()) else {
        return;
    };
    let inner = boxed(buf, rect, Some(title), "");
    for ((words, keys, _), (y, _)) in lines.iter().zip(card_lines(model)) {
        put(buf, inner, 1, y - inner.y, words, Style::new());
        let x = inner.width.saturating_sub(width(keys) + 1);
        put(buf, inner, x, y - inner.y, keys, Style::new().fg(ACCENT));
    }
}

/// The menu a right click opened: each item's words, the one the keys are
/// on reversed.
fn menu_box(model: &Model, buf: &mut Buffer) {
    let Some(menu) = model.menu_open() else {
        return;
    };
    let rect = menu_rect(model);
    if rect.is_empty() {
        return;
    }
    let inner = boxed(buf, rect, None, "");
    let items = menu_items(model, &menu.target);
    for (y, at) in menu_rows(model) {
        let Some((does, words)) = items.get(at) else {
            continue;
        };
        let style = if *does == menu.picked {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        let text = cut(&format!(" {words} "), inner.width);
        let line = format!("{text:<0$}", usize::from(inner.width));
        buf.set_stringn(inner.x, y, line, usize::from(inner.width), style);
    }
    if let (Some(y), Some(error)) = (menu_error_row(model), menu.error.as_deref()) {
        let text = cut(&format!(" {error}"), inner.width);
        let red = Style::new().fg(Color::Red);
        buf.set_stringn(inner.x, y, text, usize::from(inner.width), red);
    }
}

/// The keys the keys sheet names on its bottom border.
const HELP_FOOT: &str = " \u{2191}\u{2193} scroll \u{b7} Esc ";

/// The keys sheet, from row `scroll`: each heading bold, each key in the
/// accent colour in a column as wide as the widest, its words plain.
fn help_box(model: &Model, scroll: u16, buf: &mut Buffer) {
    let rect = help_rect(model);
    if rect.is_empty() {
        return;
    }
    let inner = boxed(buf, rect, Some(" keys "), HELP_FOOT);
    let lines = help_lines(model);
    let keys = (lines.iter())
        .filter(|(_, words)| !words.is_empty())
        .map(|(key, _)| width(key))
        .max()
        .unwrap_or(0);
    // The menu's groups are headings within its section, a level in.
    let deep: Vec<bool> = (lines.iter())
        .scan(false, |menu, (key, words)| {
            if key.is_empty() {
                *menu = false;
            }
            let deep = *menu && key != "menu";
            *menu = *menu || (key == "menu" && words.is_empty());
            Some(deep)
        })
        .collect();
    let left = inner.x.saturating_add(1);
    let words_at = left.saturating_add(keys + 6);
    let shown = lines.iter().zip(deep).skip(usize::from(scroll));
    for (((key, words), deep), y) in shown.zip(inner.y..inner.bottom()) {
        let from = left.saturating_add(if deep { 2 } else { 0 });
        let room = inner.right().saturating_sub(from);
        if words.is_empty() {
            let bold = Style::new().add_modifier(Modifier::BOLD);
            buf.set_stringn(from, y, cut(key, room), usize::from(room), bold);
            continue;
        }
        let at = from.saturating_add(2);
        let key_room = inner.right().saturating_sub(at);
        let accent = Style::new().fg(ACCENT);
        buf.set_stringn(at, y, cut(key, key_room), usize::from(key_room), accent);
        let words_room = inner.right().saturating_sub(words_at);
        let text = cut(words, words_room);
        buf.set_stringn(words_at, y, text, usize::from(words_room), Style::new());
    }
}

/// A drawn process's screen and mark, and its cursor if it is in focus.
fn process(model: &Model, path: &Path, area: &Area, buf: &mut Buffer) -> Option<(u16, u16)> {
    let pane = model.pane(path)?;
    let selection = model.selection().filter(|s| s.path == *path);
    pane_cells(pane, area, selection, buf);
    mark(model, path, pane, area, buf);
    pane_cursor(pane, area).filter(|_| model.focus() == Some(path))
}

/// The character of a line that leaves its cell up, down, left and right.
fn line_glyph(sides: (bool, bool, bool, bool)) -> &'static str {
    match sides {
        (true, true, true, true) => "\u{253c}",
        (true, true, false, true) => "\u{251c}",
        (true, true, true, false) => "\u{2524}",
        (false, true, true, true) => "\u{252c}",
        (true, false, true, true) => "\u{2534}",
        (false, true, false, true) => "\u{250c}",
        (false, true, true, false) => "\u{2510}",
        (true, false, false, true) => "\u{2514}",
        (true, false, true, false) => "\u{2518}",
        (false, false, _, _) => "\u{2500}",
        _ => UPRIGHT,
    }
}

/// The lines between the `tiled` panes: every cell of the tab no pane covers,
/// each joined to those beside it and to the panel's edge, and bright along the
/// pane in focus.
fn dividers(model: &Model, tiled: &[(Path, Area)], buf: &mut Buffer) {
    if tiled.len() < 2 {
        return;
    }
    let tab = model.area();
    let bounds = Rect::new(tab.col, tab.row, tab.cols.get(), tab.rows.get());
    let inside = |area: &Area| Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
    let on_line = |x: u16, y: u16| {
        let at = Position::new(x, y);
        bounds.contains(at) && !tiled.iter().any(|(_, area)| inside(area).contains(at))
    };
    let lit = tiled
        .iter()
        .find(|(path, _)| model.focus() == Some(path))
        .map(|(_, area)| inside(area).outer(Margin::new(1, 1)));
    for y in bounds.rows().map(|row| row.y) {
        for x in bounds.columns().map(|column| column.x) {
            if !on_line(x, y) {
                continue;
            }
            let sides = (
                y > 0 && on_line(x, y - 1),
                on_line(x, y + 1),
                x > 0 && on_line(x - 1, y),
                on_line(x + 1, y),
            );
            let bright = lit.is_some_and(|lit| lit.contains(Position::new(x, y)));
            let colour = if bright { ACCENT } else { QUIET };
            if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                cell.reset();
                cell.set_symbol(line_glyph(sides));
                cell.set_style(Style::new().fg(colour));
            }
            if x == bounds.x
                && sides.3
                && model.panel_width() > 0
                && let Some(edge) = buf.cell_mut(Position::new(x - 1, y))
            {
                edge.set_symbol("\u{251c}");
            }
        }
    }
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

/// Writes `text` at (`x`, `y`), cut at the edge of `bounds`.
fn put(buf: &mut Buffer, bounds: Rect, x: u16, y: u16, text: &str, style: Style) {
    if y >= bounds.height || x >= bounds.width {
        return;
    }
    let room = usize::from(bounds.width - x);
    buf.set_stringn(bounds.x + x, bounds.y + y, text, room, style);
}

/// The view's name, then the tabs, the one shown bright; a tab not shown
/// colours its mark, but for idle, which stays quiet.
fn tab_line(model: &Model, buf: &mut Buffer, screen: Rect) {
    put(buf, screen, 0, 0, &view_label(model), RIBBON);
    for (tab, x, cols) in tabs(model) {
        let shown = model.shown() == Some(&tab);
        let style = if shown { BRIGHT } else { RIBBON };
        put(buf, screen, x, 0, &tab_label(model, &tab), style);
        if let Some(activity) = model.tab_activity(&tab)
            && !shown
            && activity != Activity::Idle
            && cols > 1
            && x + 1 < screen.width
        {
            tint(buf, x + 1, 0, activity);
        }
    }
}

/// The panel: the summary line, quiet, then the tree, the row marked bright,
/// or reversed while keys move it, each row's age or rollup at its right,
/// each detail quiet under its session's name, and the line at its edge.
fn panel(model: &Model, buf: &mut Buffer) {
    let cols = model.panel_width();
    if cols == 0 {
        return;
    }
    let area = model.area();
    let rows = area.rows.get();
    let edge = Rect::new(0, area.row, cols, rows);
    for y in 0..rows {
        put(buf, edge, cols - 1, y, UPRIGHT, Style::new().fg(QUIET));
    }
    let bounds = Rect::new(0, area.row, cols.saturating_sub(1), rows);
    let marked = marked_row(model);
    let moving = *model.mode() == Mode::InPanel;
    for (line, y) in panel_rows(model).into_iter().zip(0..) {
        let (path, depth) = match line {
            PanelLine::Row(path, depth) => (path, depth),
            PanelLine::Older => {
                put(buf, bounds, 0, y, OLDER, Style::new().fg(QUIET));
                continue;
            }
            PanelLine::Detail(_, depth, text) => {
                let x = detail_at(depth);
                let text = cut(&text, bounds.width.saturating_sub(x));
                put(buf, bounds, x, y, &text, Style::new().fg(QUIET));
                continue;
            }
            PanelLine::Summary => {
                let text = cut(&summary_text(model).unwrap_or_default(), bounds.width);
                put(buf, bounds, 0, y, &text, Style::new().fg(QUIET));
                continue;
            }
        };
        let is_marked = marked.as_ref() == Some(&path);
        let style = match (is_marked, moving) {
            (true, true) => Style::new().fg(ACCENT).add_modifier(Modifier::REVERSED),
            (true, false) => Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
            _ if model.is_hidden(&path) => Style::new().fg(QUIET),
            _ => Style::new(),
        };
        // A flash lights the row, unless the keys' selection reverses it.
        let flashes = model.flashing(&path) && !(is_marked && moving);
        let style = if flashes { style.bg(FLASH) } else { style };
        if is_marked && moving || flashes {
            let blank = " ".repeat(usize::from(bounds.width));
            put(buf, bounds, 0, y, &blank, style);
        }
        let (left, right) = row_text(model, &path, depth, bounds.width);
        put(buf, bounds, 0, y, &left, style);
        let at = fold_mark(depth).end;
        // The glyph, unless a deep row's cut left it out or put its `…`
        // there: a glyph kept always has a column after it.
        // On the row the keys select, the glyph is the row's, so the band is
        // whole; its shape still says the state.
        let selected = is_marked && moving;
        if let Some(activity) = model.activity(&path)
            && at + 1 < width(&left)
            && !selected
        {
            tint_apart(buf, (at, bounds.y + y), bounds.width, activity, flashes);
        }
        if right.is_empty() {
            continue;
        }
        let x = bounds.width.saturating_sub(width(&right));
        let quiet = if is_marked || flashes {
            style
        } else {
            Style::new().fg(QUIET)
        };
        put(buf, bounds, x, y, &right, quiet);
        if let Some((rolled, _)) = model.rollup(&path).filter(|_| model.is_project(&path))
            && !selected
        {
            tint_apart(buf, (x, bounds.y + y), bounds.width, rolled, flashes);
        }
    }
}

/// Sets the glyph at (`x`, `y`), inside a panel `cols` wide, apart from its
/// row in `activity`'s colour, on the flash's background while its row
/// flashes.
fn tint_apart(buf: &mut Buffer, (x, y): (u16, u16), cols: u16, activity: Activity, lit: bool) {
    let style = if lit {
        apart(activity).bg(FLASH)
    } else {
        apart(activity)
    };
    if x < cols
        && let Some(cell) = buf.cell_mut(Position::new(x, y))
    {
        cell.set_style(style);
    }
}

/// A process's screen, cell by cell, in its area: cut where the screen is
/// larger, blank where it is smaller.
fn pane_cells(pane: &Pane, area: &Area, selection: Option<&Selection>, buf: &mut Buffer) {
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
            let at = row
                .checked_sub(top)
                .and_then(|r| Some((r, screen.cell(r, col)?)));
            match at {
                Some((_, cell)) if cell.is_wide_continuation() => {
                    out.set_symbol("");
                }
                Some((_, cell)) => {
                    let text = cell.contents();
                    // A wide character the edge cuts would spill into the
                    // next pane's first column.
                    let cut = cell.is_wide() && col + 1 == area.cols.get();
                    out.set_symbol(if text.is_empty() || cut { " " } else { text });
                    out.set_style(cell_style(cell));
                }
                None => {}
            }
            // Only a cell of the screen is the process's to select.
            let held = at.is_some_and(|(r, _)| selection.is_some_and(|s| s.holds((r, col))));
            if held {
                out.modifier.toggle(Modifier::REVERSED);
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

/// A saved pane's command, and the pane's mark at the right of its first row:
/// its state when it is not live, and how far back it is scrolled.
fn mark(model: &Model, path: &Path, pane: &Pane, area: &Area, buf: &mut Buffer) {
    let bounds = Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
    let back = pane.parser.screen().scrollback();
    let state = match pane.state {
        PaneState::Live => None,
        PaneState::Stale => Some("out of date".to_string()),
        PaneState::Exited(Code::Exit(n)) => Some(format!("exited {n}")),
        PaneState::Exited(Code::Signal(n)) => Some(format!("signal {n}")),
        PaneState::Saved => {
            if let Some(process) = model.tree().get(path) {
                let mut words = vec![process.command.program()];
                words.extend(process.command.args().iter().map(String::as_str));
                let command = words.join(" ");
                put(buf, bounds, 0, 0, &command, Style::new());
            }
            Some("saved".to_string())
        }
    };
    let scrolled = (back > 0).then(|| format!("{back} rows back"));
    let words: Vec<String> = state.into_iter().chain(scrolled).collect();
    // A session's activity leads the mark, in its own colour.
    let activity = model.activity(path);
    let glyph = activity.map(|a| format!(" {} ", a.glyph()));
    let text = (!words.is_empty()).then(|| format!(" {} ", words.join(", ")));
    let total = glyph.as_deref().map_or(0, width) + text.as_deref().map_or(0, width);
    if total == 0 {
        return;
    }
    let x = bounds.width.saturating_sub(total);
    if let (Some(glyph), Some(activity)) = (&glyph, activity) {
        put(buf, bounds, x, 0, glyph, apart(activity));
    }
    if let Some(text) = &text {
        let x = x + glyph.as_deref().map_or(0, width);
        put(
            buf,
            bounds,
            x,
            0,
            text,
            Style::new().add_modifier(Modifier::REVERSED),
        );
    }
}

/// Where the process's own cursor is on the terminal, when its screen shows one.
fn pane_cursor(pane: &Pane, area: &Area) -> Option<(u16, u16)> {
    let screen = pane.parser.screen();
    if screen.hide_cursor()
        || screen.scrollback() > 0
        || !matches!(pane.state, PaneState::Live | PaneState::Stale)
    {
        return None;
    }
    let (row, col) = screen.cursor_position();
    let row = row + screen_top(pane);
    (row < area.rows.get() && col < area.cols.get()).then(|| (area.col + col, area.row + row))
}

/// The foot bar: what the mode asks, the last error or a toast at the left, and the
/// keys the mode accepts where `chrome` places them, which win when there is
/// not room for both. Returns where the cursor goes when the user is typing a
/// line, unless the keys take every column.
fn foot_line(model: &Model, buf: &mut Buffer, screen: Rect) -> Option<(u16, u16)> {
    let y = screen.height.checked_sub(1)?;
    let (left, typed) = match model.mode() {
        Mode::Work
        | Mode::Prefix
        | Mode::InPanel
        | Mode::Arrange
        | Mode::Resize
        | Mode::Inbox { .. } => (String::new(), None),
        Mode::Form(_) | Mode::Palette(_) | Mode::Help { .. } | Mode::Menu(_) => {
            (String::new(), None)
        }
        Mode::Line(field, text) => {
            let label = match field {
                Field::Process(tab) => format!("start in {}: ", model.label_of(tab)),
                Field::Rename(path) => format!("rename {}: ", model.label_of(path)),
                Field::SendTo { .. } => "send to: ".to_string(),
            };
            (label, Some(text.as_str()))
        }
        Mode::Confirm(list) => {
            let text = match list.as_slice() {
                [] => "end nothing? ".to_string(),
                [one] => format!("end {}? ", model.label_of(one)),
                [first, rest @ ..] => {
                    let first = model.label_of(first);
                    format!("end {first} and {} below it? ", rest.len())
                }
            };
            (text, None)
        }
    };
    let placed = foot(model, screen.width);
    let x = placed.first().map_or(screen.width, |p| p.x);
    let plain = Style::new();
    let mut cursor = None;
    // An error outranks the words, which give way first.
    match (foot_error(model), typed) {
        (Some(error), _) => {
            // What an action did is said plainly, an error in red.
            let style = if model.error().is_some() {
                Style::new().fg(Color::Red)
            } else {
                plain
            };
            put(buf, screen, 0, y, error, style);
        }
        (None, None) if let Some(toast) = foot_toast(model) => {
            put(buf, screen, 0, y, toast, Style::new().fg(ACCENT));
        }
        // Beside the key guide, quietly, a bot stopped or missing.
        (None, None) if let Some(note) = foot_note(model) => {
            put(buf, screen, 0, y, note, Style::new().fg(QUIET));
        }
        // A line too long for the room shows its end, where the cursor is,
        // before a column kept for the cursor; the label gives up its end
        // to it but keeps up to half the room, and is cut by the keys while
        // nothing is typed. The end is measured whole, since a character
        // with a variation selector is wider than its chars.
        (None, Some(text)) => {
            let room = x.saturating_sub(1);
            let text_room = room - width(&left).min(room / 2);
            let mut shown = String::new();
            for c in text.chars().rev() {
                let longer = format!("{c}{shown}");
                if width(&longer) > text_room {
                    break;
                }
                shown = longer;
            }
            let at = width(&left).min(room.saturating_sub(width(&shown)));
            // A label the line cuts says so, in a column of its own, so a
            // wide character the cut splits cannot hide it.
            let cut = !text.is_empty() && at > 0 && at < width(&left);
            let label_cols = match (text.is_empty(), cut) {
                (true, _) => x,
                (false, true) => at - 1,
                (false, false) => at,
            };
            put(
                buf,
                Rect::new(0, 0, label_cols, screen.height),
                0,
                y,
                &left,
                plain,
            );
            if cut {
                put(buf, screen, at - 1, y, "\u{2026}", plain);
            }
            put(buf, screen, at, y, &shown, plain);
            cursor = (x > 0).then(|| (at + width(&shown), y));
        }
        (None, None) => put(buf, screen, 0, y, &left, plain),
    }
    let keys = key_line(model, &placed);
    keys.render(Rect::new(x, y, screen.width - x, 1), buf);
    cursor
}

/// The foot's items as they are placed, as ribbons: a key and its words. The
/// keys of the mode are bright, and in `Work` only the menu's, since the rest
/// wait for it; the item the menu's arrows are on is bright whole. A key whose
/// words gave way stands alone on the rest's colour, or bright while the
/// arrows are on it.
fn key_line(model: &Model, placed: &[Placed]) -> Line<'static> {
    placed
        .iter()
        .flat_map(|p| {
            let on = *model.mode() == Mode::Prefix
                && MENU_ITEMS.get(model.menu()).map(|i| i.press) == Some(p.item.press);
            let [first, second] = ribbons(model, &p.item, p.worded);
            let styles = if p.worded {
                let waits = p.item.optional;
                let key = if waits { RIBBON_KEY } else { BRIGHT };
                (key, if on { BRIGHT } else { RIBBON })
            } else {
                (RIBBON, if on { BRIGHT } else { RIBBON_KEY })
            };
            [
                Span::styled(first, styles.0),
                Span::styled(second, styles.1),
            ]
        })
        .collect()
}

/// `text` on one line, its line breaks and other controls blanks, cut to
/// `room` columns as [`cut`] cuts.
fn one_line(text: &str, room: u16) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cut(&text, room)
}

/// How long ago `then` was at `now`, both in milliseconds since the epoch.
fn age(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then) / 1000;
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..172_800 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// A link as the inbox shows it: without its scheme.
fn short_link(link: &str) -> &str {
    ["https://", "http://"]
        .iter()
        .find_map(|scheme| link.strip_prefix(scheme))
        .unwrap_or(link)
}

/// The lines an item takes on the inbox screen, each with whether it is
/// the item's first: its source, age and first link or text, then its text
/// under a link, then where a cut send goes.
fn item_lines(model: &Model, intake: &inbox::Intake, mark: &str) -> Vec<(String, Style)> {
    let Some(item) = intake.item() else {
        return Vec::new();
    };
    let source = match item.source {
        inbox::Source::Telegram => "telegram",
        inbox::Source::Terminal => "terminal",
        inbox::Source::Agent => "agent",
    };
    let head = format!(
        " {mark} {source:<8}  {:>3}  ",
        age(model.now(), item.received)
    );
    let indent = " ".repeat(usize::from(width(&head)));
    let note = format!("\"{}\"", item.text);
    let style = if mark == SELECTED {
        Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let mut lines = Vec::new();
    match item.links.first() {
        Some(link) => {
            lines.push((format!("{head}{}", short_link(link)), style));
            if !item.text.is_empty() {
                lines.push((format!("{indent}{note}"), Style::new()));
            }
        }
        None => lines.push((format!("{head}{note}"), style)),
    }
    if let inbox::Intake::Sending { to, .. } = intake {
        let to = model.label_of(to);
        let line = format!("{indent}sending to {to}: Enter finishes");
        lines.push((line, Style::new().fg(Color::Yellow)));
    }
    lines
}

/// The projects the inbox offers, numbered in the panel's order; while a
/// filter is typed, those whose labels hold it.
fn send_to_line(model: &Model) -> String {
    let filter = match model.mode() {
        Mode::Line(Field::SendTo { .. }, text) => Some(text.to_lowercase()),
        _ => None,
    };
    let targets = model.send_targets();
    let offered: Vec<String> = targets
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            filter
                .as_ref()
                .is_none_or(|f| model.label_of(p).to_lowercase().contains(f))
        })
        .map(|(n, p)| match n {
            0..9 => format!("{} {}", n + 1, model.label_of(p)),
            _ => model.label_of(p).to_string(),
        })
        .collect();
    if targets.is_empty() {
        return " send to: no project yet".into();
    }
    format!(" send to:  {}", offered.join("   "))
}

/// The inbox screen, over the panes' area: how many items wait, whether the
/// intake is stopped, the items newest first with the row selected marked,
/// and the projects an item goes to by number.
fn inbox_screen(model: &Model, buf: &mut Buffer) {
    let area = model.area();
    let bounds = Rect::new(area.col, area.row, area.cols.get(), area.rows.get());
    let room = bounds.width;
    let items = model.unsorted();
    let selected = match model.mode() {
        Mode::Inbox { selected } | Mode::Line(Field::SendTo { selected }, _) => *selected,
        _ => 0,
    };
    let mut top: Vec<(String, Style)> = vec![(
        format!(" inbox \u{b7} {} unsorted", items.len()),
        Style::new().add_modifier(Modifier::BOLD),
    )];
    if let Some(bot) = intake_note(model) {
        top.push((format!(" {bot}"), Style::new().fg(Color::Red)));
    }
    let rule = "\u{2500}".repeat(usize::from(room));
    top.push((rule.clone(), Style::new().fg(QUIET)));
    let bottom = [
        (rule, Style::new().fg(QUIET)),
        (send_to_line(model), Style::new()),
    ];
    let rows = bounds.height;
    let middle = usize::from(rows).saturating_sub(top.len() + bottom.len());
    let mut listed: Vec<Vec<(String, Style)>> = items
        .iter()
        .enumerate()
        .map(|(n, (_, _, intake))| {
            let mark = if n == selected { SELECTED } else { " " };
            item_lines(model, intake, mark)
        })
        .collect();
    if listed.is_empty() {
        listed.push(vec![(" nothing to sort".into(), Style::new().fg(QUIET))]);
    }
    // The first item shown is the one that keeps the selected in view.
    let mut first = 0;
    while first < selected
        && listed[first..=selected.min(listed.len() - 1)]
            .iter()
            .map(Vec::len)
            .sum::<usize>()
            > middle
    {
        first += 1;
    }
    let shown: Vec<(String, Style)> = listed[first..]
        .iter()
        .flatten()
        .take(middle)
        .cloned()
        .collect();
    let mut y: u16 = 0;
    for (text, style) in top.into_iter().chain(shown) {
        put(buf, bounds, 0, y, &one_line(&text, room), style);
        y += 1;
    }
    let below = rows.saturating_sub(2);
    for ((text, style), at) in bottom.into_iter().zip(below..) {
        if at >= y {
            put(buf, bounds, 0, at, &one_line(&text, room), style);
        }
    }
}
