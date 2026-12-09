//! Where the frontend's own things lie on the terminal. `draw` puts them there
//! and `step` reads a click from the same answers, so what the user sees is
//! what the user clicks.

use std::ops::Range;

use crossterm::event::KeyCode;
use mux::{Activity, Area, Edge};
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;
use ratatui::widgets::Borders;
use wire::Path;

use workspaces::Kind;

use super::form::{FormField, FormKind, fields, folder_choices, picked_row};
use super::menu;
use super::model::{Agent, Mode, Model, Pane, PaneState, TermSize};
use super::palette;

/// A group of the menu's keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// What makes a session, a project or a process.
    Make,
    /// What moves to a session, a tab, a pane or the panel.
    GoTo,
    /// What acts on the pane in focus.
    Pane,
    /// What changes the view itself.
    View,
}

impl Group {
    /// Its title, as the key guide and the help sheet show it.
    pub fn title(self) -> &'static str {
        match self {
            Group::Make => "make",
            Group::GoTo => "go to",
            Group::Pane => "pane",
            Group::View => "view",
        }
    }
}

/// What a command needs to act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// Nothing: it always runs.
    Nothing,
    /// A tab shown.
    Tab,
    /// A process in focus.
    Focus,
}

/// A key of the menu: what the key guide, the commands palette and the help
/// sheet all say of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    /// The key pressed after the prefix.
    pub key: char,
    /// Its group.
    pub group: Group,
    /// Its short words, beside the key.
    pub word: &'static str,
    /// Its name in the commands palette.
    pub name: &'static str,
    /// What it needs to act on.
    pub needs: Needs,
}

const fn command(
    key: char,
    group: Group,
    word: &'static str,
    name: &'static str,
    needs: Needs,
) -> Command {
    Command {
        key,
        group,
        word,
        name,
        needs,
    }
}

/// Every key of the menu, group by group: the one table the key guide, the
/// commands palette and the help sheet are drawn from.
pub const COMMANDS: &[Command] = &[
    command('a', Group::Make, "session", "new session", Needs::Nothing),
    command('w', Group::Make, "project", "new project", Needs::Nothing),
    command('s', Group::Make, "process", "new process", Needs::Tab),
    command(' ', Group::GoTo, "find", "go to\u{2026}", Needs::Nothing),
    command(
        'j',
        Group::GoTo,
        "needs you",
        "next that needs you",
        Needs::Nothing,
    ),
    command('i', Group::GoTo, "inbox", "the inbox", Needs::Nothing),
    command('t', Group::GoTo, "next tab", "next tab", Needs::Tab),
    command('n', Group::GoTo, "next pane", "next pane", Needs::Focus),
    command('p', Group::GoTo, "panel", "into the panel", Needs::Nothing),
    command('z', Group::Pane, "zoom", "zoom pane", Needs::Focus),
    command('m', Group::Pane, "arrange", "arrange panes", Needs::Tab),
    command('r', Group::Pane, "run again", "run again", Needs::Focus),
    command('l', Group::Pane, "rename", "rename", Needs::Tab),
    command('e', Group::Pane, "end", "end", Needs::Focus),
    command(
        'f',
        Group::View,
        "hide panel",
        "hide the panel",
        Needs::Nothing,
    ),
    command('c', Group::View, "close tab", "close tab", Needs::Tab),
    command(
        ':',
        Group::View,
        "commands",
        "commands\u{2026}",
        Needs::Nothing,
    ),
    command('?', Group::View, "keys", "all keys", Needs::Nothing),
    command('q', Group::View, "quit", "quit the view", Needs::Nothing),
];

/// The command of `key`, if the menu binds it.
pub fn command_of(key: char) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.key == key)
}

/// A key as the guide and the palettes name it: `Space` for the blank.
pub fn key_name(key: char) -> String {
    match key {
        ' ' => "Space".to_string(),
        other => other.to_string(),
    }
}

/// The words `command` shows beside its key now: `f`'s say it shows the
/// panel while the panel is hidden.
pub fn command_word(model: &Model, command: &Command) -> &'static str {
    if command.key == 'f' && !model.panel().shown {
        "show panel"
    } else {
        command.word
    }
}

/// The name the commands palette gives `command` now, as
/// [`command_word`] says it.
pub fn command_name(model: &Model, command: &Command) -> &'static str {
    if command.key == 'f' && !model.panel().shown {
        "show the panel"
    } else {
        command.name
    }
}

/// Whether `command` has what it acts on, so it does something.
pub fn can_run(model: &Model, command: &Command) -> bool {
    why_not(model, command).is_none()
}

/// Why `command` would do nothing now: no tab shown or no process in focus
/// as it needs, nothing to rename, a process running that would run again,
/// or no other pane or tab to move to.
pub fn why_not(model: &Model, command: &Command) -> Option<&'static str> {
    let needed = match command.needs {
        Needs::Nothing => true,
        Needs::Tab => model.shown().is_some(),
        Needs::Focus => model.focus().is_some(),
    };
    if !needed {
        return Some(palette::NOTHING_IN_FOCUS);
    }
    let running = model
        .focus()
        .and_then(|f| model.pane(f))
        .is_some_and(|pane| !matches!(pane.state, PaneState::Exited(_) | PaneState::Saved));
    let drawn = model.layout_with(None).map_or(0, |l| l.drawn.len());
    match command.key {
        'l' if model.focus().is_none() && model.shown().is_none_or(Path::is_root) => {
            Some(palette::NOTHING_IN_FOCUS)
        }
        'r' if running => Some(IT_IS_RUNNING),
        'n' if drawn < 2 => Some(NO_OTHER_PANE),
        't' if model.tabs().len() < 2 => Some(NO_OTHER_TAB),
        _ => None,
    }
}

/// Why `run again` does nothing on a process that runs.
pub const IT_IS_RUNNING: &str = "it is running";
/// Why `next pane` does nothing on a tab of one pane.
pub const NO_OTHER_PANE: &str = "no other pane";
/// Why `next tab` does nothing in a view of one tab.
pub const NO_OTHER_TAB: &str = "no other tab";

/// What a foot item does when pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Opens the menu.
    Menu,
    /// Does the action of this key of the menu.
    Action(char),
    /// Is this key, in the mode shown.
    Key(KeyCode),
    /// Says what keys do, and is not a button.
    Nothing,
}

/// A key or button at the foot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// Its label.
    pub key: &'static str,
    /// What it does, in words that give way first.
    pub does: &'static str,
    /// What pressing it does.
    pub press: Press,
    /// Whether it leaves the foot when there is no room for it.
    pub optional: bool,
}

const fn item(key: &'static str, does: &'static str, press: Press) -> Item {
    Item {
        key,
        does,
        press,
        optional: false,
    }
}

/// The menu item of `code`, labelled `key`: its action.
const fn action(key: &'static str, code: char, does: &'static str) -> Item {
    item(key, does, Press::Action(code))
}

/// A menu item on the foot in `Work`: there with its words while they fit,
/// clicked as it is, or pressed after the prefix.
const fn spare(key: &'static str, code: char, does: &'static str) -> Item {
    Item {
        optional: true,
        ..action(key, code, does)
    }
}

/// The foot while working: the menu, and a few of its keys, each with its
/// words, while they fit.
pub const WORK_ITEMS: &[Item] = &[
    item("Ctrl+Space", "menu", Press::Menu),
    spare("a", 'a', "session"),
    spare("Space", ' ', "find"),
    spare(":", ':', "commands"),
    spare("?", '?', "keys"),
];
/// The menu, in the order of [`COMMANDS`], as `step` binds its letters and
/// walks it with arrows: the foot after the prefix where the key guide does
/// not fit.
pub const MENU_ITEMS: &[Item] = &[
    action("a", 'a', "session"),
    action("w", 'w', "project"),
    action("s", 's', "process"),
    action("Space", ' ', "find"),
    action("j", 'j', "needs you"),
    action("i", 'i', "inbox"),
    action("t", 't', "next tab"),
    action("n", 'n', "next pane"),
    action("p", 'p', "panel"),
    action("z", 'z', "zoom"),
    action("m", 'm', "arrange"),
    action("r", 'r', "run again"),
    action("l", 'l', "rename"),
    action("e", 'e', "end"),
    action("f", 'f', "hide panel"),
    action("c", 'c', "close tab"),
    action(":", ':', "commands"),
    action("?", '?', "keys"),
    action("q", 'q', "quit"),
];
/// The foot after the prefix while the key guide shows the menu.
pub const MENU_FOOT_ITEMS: &[Item] = &[item("Esc", "cancel", Press::Key(KeyCode::Esc))];
/// The keys while they move in the panel.
pub const PANEL_ITEMS: &[Item] = &[
    item("\u{2191}\u{2193}", "move", Press::Nothing),
    item("Enter", "open", Press::Key(KeyCode::Enter)),
    item("Space", "fold", Press::Key(KeyCode::Char(' '))),
    item("l", "rename", Press::Key(KeyCode::Char('l'))),
    item("e", "end", Press::Key(KeyCode::Char('e'))),
    item("Esc", "leave", Press::Key(KeyCode::Esc)),
];
/// The keys of arrange mode.
pub const ARRANGE_ITEMS: &[Item] = &[
    item("arrows", "move it", Press::Nothing),
    item("h", "hide it", Press::Key(KeyCode::Char('h'))),
    item(
        "f",
        "float it, or tile it again",
        Press::Key(KeyCode::Char('f')),
    ),
    item("r", "resize it", Press::Key(KeyCode::Char('r'))),
    item(
        "d",
        "this tab back to its default",
        Press::Key(KeyCode::Char('d')),
    ),
    item("Esc", "done", Press::Key(KeyCode::Esc)),
];
/// The keys of resize mode.
pub const RESIZE_ITEMS: &[Item] = &[
    item("arrows", "size it", Press::Nothing),
    item("Enter", "done", Press::Key(KeyCode::Enter)),
    item("Esc", "done", Press::Key(KeyCode::Esc)),
];
/// The keys while a line is typed at the foot.
pub const LINE_ITEMS: &[Item] = &[
    item("Enter", "ok", Press::Key(KeyCode::Enter)),
    item("Esc", "cancel", Press::Key(KeyCode::Esc)),
];
/// The foot of a new session's form: its keys, each pressed as the key.
pub const SESSION_FORM_ITEMS: &[Item] = &[
    item("Enter", "start", Press::Key(KeyCode::Enter)),
    item("Tab", "next field", Press::Key(KeyCode::Tab)),
    item("Esc", "cancel", Press::Key(KeyCode::Esc)),
];
/// The foot of a new project's form.
pub const PROJECT_FORM_ITEMS: &[Item] = &[
    item("Enter", "make", Press::Key(KeyCode::Enter)),
    item("\u{2191}\u{2193}", "pick", Press::Nothing),
    item("Tab", "next field", Press::Key(KeyCode::Tab)),
    item("Esc", "cancel", Press::Key(KeyCode::Esc)),
];
/// The keys of the inbox screen.
pub const INBOX_ITEMS: &[Item] = &[
    item("\u{2191}\u{2193}", "move", Press::Nothing),
    item("1-9", "send", Press::Nothing),
    item("/", "filter", Press::Key(KeyCode::Char('/'))),
    item("d", "dismiss", Press::Key(KeyCode::Char('d'))),
    item("Enter", "open link", Press::Key(KeyCode::Enter)),
    item("r", "run bot", Press::Key(KeyCode::Char('r'))),
    item("Esc", "back", Press::Key(KeyCode::Esc)),
];
/// The keys while an end waits to be confirmed.
pub const CONFIRM_ITEMS: &[Item] = &[
    item("y", "end", Press::Key(KeyCode::Char('y'))),
    item("other", "cancels", Press::Key(KeyCode::Esc)),
];
/// The keys of a palette, which its box names on its border.
pub const PALETTE_ITEMS: &[Item] = &[
    item("\u{2191}\u{2193}", "pick", Press::Nothing),
    item("Enter", "go or run", Press::Nothing),
    item(">", "commands, typed first", Press::Nothing),
    item("Esc", "cancel", Press::Nothing),
];
/// The keys of the keys sheet, which its box names on its border.
pub const HELP_ITEMS: &[Item] = &[
    item("\u{2191}\u{2193}", "scroll", Press::Nothing),
    item("Esc q ?", "close", Press::Nothing),
];
/// What the mouse does beyond a click.
pub const MOUSE_ITEMS: &[Item] = &[item("right-click", "what it can do", Press::Nothing)];

/// A foot item where it lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// The item.
    pub item: Item,
    /// Its place in its mode's list.
    pub index: usize,
    /// Its first column.
    pub x: u16,
    /// Its columns, the blank before it and any words included.
    pub width: u16,
    /// Whether its words show.
    pub worded: bool,
}

/// The foot items of the mode: the menu's say each command's words now,
/// as [`command_word`] does.
fn items(model: &Model) -> Vec<Item> {
    let words_now = |item: &Item| match item.press {
        Press::Action(key) => command_of(key).map_or(*item, |command| Item {
            does: command_word(model, command),
            ..*item
        }),
        _ => *item,
    };
    match model.mode() {
        Mode::Prefix if !guide_fits(model.size) => MENU_ITEMS.iter().map(words_now).collect(),
        _ => mode_items(model).to_vec(),
    }
}

/// The foot items of the mode, as listed.
fn mode_items(model: &Model) -> &'static [Item] {
    match model.mode() {
        Mode::Work => WORK_ITEMS,
        Mode::Prefix if guide_fits(model.size) => MENU_FOOT_ITEMS,
        Mode::Prefix => MENU_ITEMS,
        Mode::InPanel => PANEL_ITEMS,
        Mode::Arrange => ARRANGE_ITEMS,
        Mode::Resize => RESIZE_ITEMS,
        Mode::Line(..) => LINE_ITEMS,
        Mode::Form(form) => match form.kind {
            FormKind::Session(_) => SESSION_FORM_ITEMS,
            FormKind::Project => PROJECT_FORM_ITEMS,
        },
        Mode::Confirm(_) => CONFIRM_ITEMS,
        Mode::Inbox { .. } => INBOX_ITEMS,
        // A box names its own keys on its border.
        Mode::Palette(_) | Mode::Help { .. } | Mode::Menu(_) => &[],
    }
}

pub(super) fn width(text: &str) -> u16 {
    u16::try_from(Line::from(text).width()).unwrap_or(u16::MAX)
}

/// The words of a foot item: its own, but for the menu's `i`, which says
/// how many items wait in the inbox, and when the intake is stopped or
/// missing.
pub fn words(model: &Model, item: &Item) -> String {
    if *model.mode() != Mode::Prefix || item.press != Press::Action('i') {
        return item.does.to_string();
    }
    let waiting = format!("{} {}", item.does, model.unsorted().len());
    if model.intake_stopped() {
        format!("{waiting}, bot stopped")
    } else if model.no_intake() {
        format!("{waiting}, no bot")
    } else {
        waiting
    }
}

/// The two ribbons a foot item is drawn as: a blank and its key when it stands
/// alone, or its key and its words, each with a blank either side.
pub fn ribbons(model: &Model, item: &Item, worded: bool) -> [String; 2] {
    if worded {
        [
            format!(" {} ", item.key),
            format!(" {} ", words(model, item)),
        ]
    } else {
        [" ".to_string(), item.key.to_string()]
    }
}

/// What the foot says at its left, which a line or a confirmation holds back:
/// the error, or else what the last action did.
pub fn foot_error(model: &Model) -> Option<&str> {
    match model.mode() {
        Mode::Line(..) | Mode::Confirm(_) => None,
        _ => model.error().or(model.note()),
    }
}

/// The toast the foot shows: in `Work`, or beside a form, as one offered
/// after the project it confirms, while no error is shown.
pub fn foot_toast(model: &Model) -> Option<&str> {
    let mode = matches!(model.mode(), Mode::Work | Mode::Form(_));
    let work = mode && foot_error(model).is_none();
    work.then(|| model.toast()).flatten()
}

/// What the foot says at its left that the keys go beside: an error, or
/// else a toast, or else, while the key guide shows, that the inbox's bot
/// is stopped or missing, as the guide's `i` has no room to say.
pub fn foot_note(model: &Model) -> Option<&str> {
    foot_error(model).or_else(|| foot_toast(model)).or_else(|| {
        (!guide_rect(model).is_empty())
            .then(|| intake_note(model))
            .flatten()
    })
}

/// What the inbox's screen and the key guide say of its bot: stopped, or
/// missing; nothing while it runs.
pub fn intake_note(model: &Model) -> Option<&'static str> {
    if model.intake_stopped() {
        Some(BOT_STOPPED)
    } else if model.no_intake() {
        Some(NO_BOT)
    } else {
        None
    }
}

/// The widest the guide's `i` says: its count is cut at 999.
const INBOX_WIDEST: &str = "inbox 999+";
/// What the inbox says while its bot is stopped.
pub const BOT_STOPPED: &str = "bot stopped: r to restart";
/// What the inbox says while there is no bot.
pub const NO_BOT: &str = "no bot: godel inbox setup telegram";

/// The foot's items on a terminal `cols` wide: every item not optional,
/// with the words of as many of the leading ones as there is room for, and
/// those optional that fit whole, with their words, after the rest's, in
/// order, so none shows as a bare key; from the left edge, or against the
/// right beside an error or a toast, a blank kept between, a line or a
/// confirmation.
pub fn foot(model: &Model, cols: u16) -> Vec<Placed> {
    let room = cols.saturating_sub(foot_note(model).map_or(0, |note| width(note) + 1));
    let columns = |item: &Item, worded| -> u16 {
        ribbons(model, item, worded)
            .iter()
            .map(|text| width(text))
            .sum()
    };
    let alone = |item: &Item| columns(item, false);
    let words = |item: &Item| columns(item, true).saturating_sub(alone(item));
    let all = items(model);
    let needed = all.iter().filter(|i| !i.optional);
    let mut used: u16 = needed.map(|i| alone(i) + words(i)).sum();
    let mut full = false;
    let kept: Vec<(usize, &Item)> = all
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            if !item.optional {
                return true;
            }
            let whole = alone(item) + words(item);
            full = full || used.saturating_add(whole) > room;
            used = used.saturating_add(if full { 0 } else { whole });
            !full
        })
        .collect();
    let taken: u16 = (kept.iter())
        .map(|(_, item)| alone(item) + if item.optional { words(item) } else { 0 })
        .sum();
    let mut left = room.saturating_sub(taken);
    let mut words_stop = false;
    let mut placed: Vec<Placed> = kept
        .into_iter()
        .map(|(index, item)| {
            if item.optional {
                let width = alone(item) + words(item);
                return Placed {
                    item: *item,
                    index,
                    x: 0,
                    width,
                    worded: true,
                };
            }
            words_stop = words_stop || words(item) > left;
            let worded = !words_stop;
            if worded {
                left -= words(item);
            }
            Placed {
                item: *item,
                index,
                x: 0,
                width: alone(item) + if worded { words(item) } else { 0 },
                worded,
            }
        })
        .collect();
    let total: u16 = placed.iter().map(|p| p.width).sum();
    let beside = foot_note(model).is_some()
        || matches!(
            model.mode(),
            Mode::Line(..) | Mode::Confirm(_) | Mode::Form(_)
        );
    let mut x = if beside {
        cols.saturating_sub(total)
    } else {
        0
    };
    for place in &mut placed {
        place.x = x;
        x = x.saturating_add(place.width);
    }
    placed
}

/// The view's name as the tab line shows it, a blank each side.
pub fn view_label(model: &Model) -> String {
    format!(" {} ", model.name())
}

/// The mark after a zoomed tab's label.
pub const ZOOMED: &str = "[z]";

/// A tab as the tab line shows it: its label, after the glyph of its
/// mark when it has one and before [`ZOOMED`] when it zooms a pane, a blank
/// each side.
pub fn tab_label(model: &Model, tab: &Path) -> String {
    let mark = model
        .tab_activity(tab)
        .map(|activity| format!("{} ", activity.glyph()))
        .unwrap_or_default();
    let zoom = if model.zoom_of(tab).is_some() {
        format!(" {ZOOMED}")
    } else {
        String::new()
    };
    format!(" {mark}{}{zoom} ", model.label_of(tab))
}

/// Each tab with its first column and its columns, on the tab line after the
/// view's name: each is its label, and a blank divides them.
pub fn tabs(model: &Model) -> Vec<(Path, u16, u16)> {
    let mut x = width(&view_label(model)).saturating_add(1);
    model
        .tabs()
        .into_iter()
        .map(|tab| {
            let cols = width(&tab_label(model, tab));
            let at = x;
            x = x.saturating_add(cols).saturating_add(1);
            (tab.clone(), at, cols)
        })
        .collect()
}

/// The row the panel marks: the row selected while the keys are in the panel,
/// or else the tab shown.
pub fn marked_row(model: &Model) -> Option<Path> {
    let rows = model.rows();
    if *model.mode() == Mode::InPanel {
        rows.into_iter().nth(model.panel().selected)
    } else {
        model.shown().filter(|s| rows.contains(s)).cloned()
    }
}

/// A line of the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelLine {
    /// How many sessions need the user and how many work, at the top while
    /// any does: a click on it is `Jump`.
    Summary,
    /// A row, and how many rows it lies under.
    Row(Path, usize),
    /// What the session of the row above, as deep, needs from the user; a
    /// click on it is a click on that row.
    Detail(Path, usize, String),
    /// The heading over what an older build kept directly under `/`, which
    /// is no row: it is not selected, and a click on it does nothing.
    Older,
}

/// The heading over what an older build kept.
pub const OLDER: &str = "older";

/// The summary line's text: `{n} need you · {m} working`, either half left
/// out at nought; none when both are.
pub fn summary_text(model: &Model) -> Option<String> {
    let (need, work) = model.needing();
    let halves: Vec<String> = [(need, "need you"), (work, "working")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, words)| format!("{n} {words}"))
        .collect();
    (!halves.is_empty()).then(|| halves.join(" \u{b7} "))
}

/// The panel's lines that fit, from the first shown: the summary line at the
/// top while there is one and room for a row under it, then the rows, with
/// the heading before the first an older build kept; the rows scroll just
/// enough to keep the marked row in view, under the summary line.
pub fn panel_rows(model: &Model) -> Vec<PanelLine> {
    let mut lines = Vec::new();
    let mut headed = false;
    for (path, depth) in model.deep_rows() {
        if !headed && depth == 0 && model.is_older(&path) {
            headed = true;
            lines.push(PanelLine::Older);
        }
        let detail = detail_text(model, &path);
        lines.push(PanelLine::Row(path.clone(), depth));
        if let Some(detail) = detail {
            lines.push(PanelLine::Detail(path, depth, detail));
        }
    }
    let height = usize::from(model.area().rows.get());
    let summary = height > 1 && summary_text(model).is_some();
    let height = height - usize::from(summary);
    let marked = marked_row(model);
    let at = lines
        .iter()
        .position(|line| matches!(line, PanelLine::Row(path, _) if Some(path) == marked.as_ref()));
    let top = at.unwrap_or(0).saturating_sub(height - 1);
    let rows = lines.into_iter().skip(top).take(height);
    summary
        .then_some(PanelLine::Summary)
        .into_iter()
        .chain(rows)
        .collect()
}

/// What a session needs from the user, said under its row: waiting,
/// `asks: <tool>`; failed unseen, `failed: API error`; done unseen, its
/// latest report's summary once the hub gave it; none for any other.
pub fn detail_text(model: &Model, path: &Path) -> Option<String> {
    let unseen = model.is_unseen(path);
    match model.activity(path)? {
        Activity::Waiting => Some(format!("asks: {}", model.waiting_on(path)?)),
        Activity::Failed if unseen => Some("failed: API error".to_string()),
        Activity::Done => model.summary(path).map(str::to_string),
        _ => None,
    }
}

/// The first column of a detail line under a row `depth` deep: two past
/// the row's sigil, under its name.
pub fn detail_at(depth: usize) -> u16 {
    fold_mark(depth).end.saturating_add(2)
}

/// A session's mark in the panel while it has no activity.
pub const SESSION: &str = "\u{25c6} ";
/// The panel's mark of a row whose rows show.
pub const OPEN: &str = "\u{25be} ";
/// The panel's mark of a row whose rows are folded.
pub const FOLDED: &str = "\u{25b8} ";

/// The glyph of `activity` in the panel: working spins on the view's clock.
pub fn panel_glyph(model: &Model, activity: Activity) -> &'static str {
    match activity {
        Activity::Working => Activity::spinner(model.now()),
        other => other.glyph(),
    }
}

/// A panel row as drawn, in `cols` columns: at the left its indent, fold
/// mark, sigil and name; at the right a session's age, unless idle, or a
/// project's rollup, as `{glyph} {count}`; a blank between, and the name cut
/// with `…` so both fit.
pub fn row_text(model: &Model, path: &Path, depth: usize, cols: u16) -> (String, String) {
    let mark = match (
        model.children(path).is_empty(),
        model.panel().folded.contains(path),
    ) {
        (true, _) => "  ",
        (false, true) => FOLDED,
        (false, false) => OPEN,
    };
    let session = model
        .tree()
        .get(path)
        .is_some_and(|p| p.kind == Kind::Session);
    let activity = model.activity(path);
    let sigil = match activity {
        Some(activity) => format!("{} ", panel_glyph(model, activity)),
        None if session => SESSION.to_string(),
        None => String::new(),
    };
    let right = match (activity, model.rollup(path)) {
        (Some(activity), _) if activity != Activity::Idle => {
            model.age(path).map(age_text).unwrap_or_default()
        }
        // A calm project, its sessions idle or seen, says nothing.
        (None, Some((rolled, count))) if model.is_project(path) && rolled != Activity::Idle => {
            format!("{} {count}", panel_glyph(model, rolled))
        }
        _ => String::new(),
    };
    let indent = " ".repeat(usize::from(fold_mark(depth).start));
    let left = format!("{indent}{mark}{sigil}");
    let beside = if right.is_empty() {
        0
    } else {
        width(&right) + 1
    };
    let room = cols.saturating_sub(beside);
    // A row so deep its indent, mark and sigil leave no room is cut too, so
    // nothing reaches its right.
    if width(&left) >= room {
        return (cut(&left, room), right);
    }
    let name = cut(model.label_of(path), room - width(&left));
    (format!("{left}{name}"), right)
}

/// `text` in at most `cols` columns: whole, or cut and ended with `…`.
pub fn cut(text: &str, cols: u16) -> String {
    if width(text) <= cols {
        return text.to_string();
    }
    if cols == 0 {
        return String::new();
    }
    let mut kept = String::new();
    for c in text.chars() {
        let longer = format!("{kept}{c}");
        if width(&longer) + 1 > cols {
            break;
        }
        kept = longer;
    }
    format!("{kept}\u{2026}")
}

/// An age in milliseconds as a chat list says it: `now` under 5 s, then
/// whole seconds, minutes, hours or days, each floored, as `45s`, `2m`, `3h`
/// or `2d`.
pub fn age_text(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..5 => "now".to_string(),
        5..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The columns of the fold mark of a panel row `depth` deep: two a level in,
/// and two wide; the row's name follows it.
pub fn fold_mark(depth: usize) -> Range<u16> {
    let at = u16::try_from(depth * 2).unwrap_or(u16::MAX);
    at..at.saturating_add(2)
}

/// What the float with inside `area` covers, and the sides of it that are
/// border: each the tab has room for, which is all four in a tab of 3 by 3 or
/// more.
pub fn float_frame(model: &Model, area: &Area) -> (Rect, Borders) {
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

/// The row of a pane its screen starts on: a pane that is not live keeps its
/// first row for its mark, so the mark covers none of the process's cells.
pub fn screen_top(pane: &Pane) -> u16 {
    u16::from(pane.state != PaneState::Live)
}

fn rect(area: &Area) -> Rect {
    Rect::new(area.col, area.row, area.cols.get(), area.rows.get())
}

/// The floating processes, those drawn last first, the one in focus before all.
fn floats_on_top<'a>(model: &Model, floating: &'a [(Path, Area)]) -> Vec<&'a (Path, Area)> {
    let mut stacked: Vec<_> = floating.iter().rev().collect();
    stacked.sort_by_key(|(path, _)| model.focus() != Some(path));
    stacked
}

/// The note of how many processes have no room, and its first column.
pub fn not_shown(model: &Model) -> Option<(String, u16)> {
    let left = model.layout()?.left;
    (left > 0).then(|| {
        let text = format!("+{left} not shown ");
        let x = model.size.cols.saturating_sub(width(&text));
        (text, x)
    })
}

/// The widest a form's box is.
const FORM_COLS: u16 = 60;
/// The most folders a form's box lists at once.
const FORM_LIST: usize = 8;
/// The columns of a form field's label, `folder` and the blank after it.
pub const FORM_LABEL: u16 = 8;

/// A row inside a form's box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormRow {
    /// The agents, to pick from.
    Agents,
    /// The folder or the name field.
    Field(FormField),
    /// This folder of [`folder_choices`], listed under the folder field
    /// while it is at hand.
    Choice(usize),
    /// Why Enter made nothing.
    Error,
}

/// Where the form's box lies, and what each of its rows inside the border
/// shows: none while no form is open. The box is centred, 60 columns wide or
/// the screen less 4, and as many rows as its fields, up to 8 folders listed
/// and its reason need, between the tab line and the foot; on a screen too
/// small for that the list gives up its rows first, then the box is cut.
fn form_box(model: &Model) -> Option<(Rect, Vec<(u16, FormRow)>)> {
    let form = model.form()?;
    let room = box_rect(model.size, FORM_COLS, u16::MAX, false).height;
    let all = fields(&form.kind);
    let error = usize::from(form.error.is_some());
    let inside = usize::from(room.saturating_sub(2));
    let choices = if form.at == FormField::Folder {
        folder_choices(model, form).len()
    } else {
        0
    };
    let listed = (choices.min(FORM_LIST)).min(inside.saturating_sub(all.len() + error));
    // The list scrolls just enough to keep the folder picked in it.
    let picked = picked_row(model, form).unwrap_or(0);
    let first = (picked + 1)
        .saturating_sub(listed.max(1))
        .min(choices.saturating_sub(listed));
    let mut shown = Vec::new();
    for field in all {
        shown.push(match field {
            FormField::Agent => FormRow::Agents,
            other => FormRow::Field(*other),
        });
        if *field == FormField::Folder {
            shown.extend((first..first + listed).map(FormRow::Choice));
        }
    }
    if error > 0 {
        shown.push(FormRow::Error);
    }
    let wanted = u16::try_from(shown.len() + 2).unwrap_or(u16::MAX);
    let rect = box_rect(model.size, FORM_COLS, wanted, false);
    shown.truncate(usize::from(rect.height.saturating_sub(2)));
    let rows_at = shown.into_iter().zip(rect.y + 1..).map(|(row, y)| (y, row));
    Some((rect, rows_at.collect()))
}

/// Where the form's box lies; nothing while no form is open.
pub fn form_rect(model: &Model) -> Rect {
    form_box(model).map_or(Rect::ZERO, |(rect, _)| rect)
}

/// The rows inside the form's box, each with the terminal row it is on.
pub fn form_rows(model: &Model) -> Vec<(u16, FormRow)> {
    form_box(model).map(|(_, rows)| rows).unwrap_or_default()
}

/// The column a form field's text starts at: past the border, a blank and
/// the label.
pub fn form_text_x(model: &Model) -> u16 {
    form_rect(model).x.saturating_add(2 + FORM_LABEL)
}

/// What the agents row says of `agent`: its name, and `not found` after it
/// when it is not on `PATH` and the row has room for every such word; else
/// its name alone, which is dim.
pub fn agent_text(model: &Model, agent: Agent) -> String {
    if model.agent_found(agent) || !says_not_found(model) {
        agent.name().to_string()
    } else {
        format!("{} not found", agent.name())
    }
}

/// Whether the agents row fits with `not found` after each agent not on
/// `PATH`, two blanks between agents, inside the form's box.
fn says_not_found(model: &Model) -> bool {
    let words = (Agent::all().into_iter()).map(|agent| {
        let name = width(agent.name());
        if model.agent_found(agent) {
            name
        } else {
            name.saturating_add(width(" not found"))
        }
    });
    let gaps = u16::try_from(Agent::all().len().saturating_sub(1)).unwrap_or(u16::MAX);
    let row = words
        .fold(0u16, u16::saturating_add)
        .saturating_add(gaps.saturating_mul(2));
    let room = form_rect(model)
        .right()
        .saturating_sub(1)
        .saturating_sub(form_text_x(model));
    row <= room
}

/// Each agent on the agents row, with its first column and its columns,
/// two blanks between them.
pub fn agent_spans(model: &Model) -> Vec<(Agent, u16, u16)> {
    // Cut to the box: an agent past its edge is not drawn, and one at the
    // edge only as far as it.
    let inside = form_rect(model).right().saturating_sub(1);
    let mut x = form_text_x(model);
    (Agent::all().into_iter())
        .filter_map(|agent| {
            let cols = width(&agent_text(model, agent));
            let at = x;
            x = x.saturating_add(cols).saturating_add(2);
            let room = inside.saturating_sub(at);
            (room > 0).then_some((agent, at, cols.min(room)))
        })
        .collect()
}

/// What lies at a cell of the form's box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormSpot {
    /// An agent's name.
    Agent(Agent),
    /// A field's row.
    Field(FormField),
    /// This folder listed.
    Choice(usize),
    /// The rest of the box.
    Inside,
}

/// What lies at (`col`, `row`) inside the form's box, if it is inside it.
fn form_spot(model: &Model, col: u16, row: u16) -> Option<FormSpot> {
    let (rect, rows) = form_box(model)?;
    if !rect.contains(Position::new(col, row)) {
        return None;
    }
    let at = rows.into_iter().find(|(y, _)| *y == row).map(|(_, r)| r);
    Some(match at {
        Some(FormRow::Agents) => (agent_spans(model).into_iter())
            .find(|(_, x, cols)| (*x..x.saturating_add(*cols)).contains(&col))
            .map_or(FormSpot::Field(FormField::Agent), |(agent, ..)| {
                FormSpot::Agent(agent)
            }),
        Some(FormRow::Field(field)) => FormSpot::Field(field),
        Some(FormRow::Choice(at)) => FormSpot::Choice(at),
        Some(FormRow::Error) | None => FormSpot::Inside,
    })
}

/// Where a box over the view lies on a terminal: centred across it, the
/// screen less 4 wide up to `most` columns, or the whole screen under 24,
/// and `wanted` rows tall, cut to the rows between the tab line and the
/// foot, or to the screen under 5 rows; it lies `third`'s share down the
/// room it leaves, a half for the middle.
fn box_rect(size: TermSize, most: u16, wanted: u16, third: bool) -> Rect {
    let TermSize { rows, cols } = size;
    let (top, room) = if rows >= 5 { (1, rows - 2) } else { (0, rows) };
    let width = if cols >= 24 {
        (cols - 4).min(most)
    } else {
        cols
    };
    let height = wanted.min(room);
    let free = room - height;
    let down = if third { free / 3 } else { free / 2 };
    Rect::new((cols - width) / 2, top + down, width, height)
}

/// The widest a palette's box is.
const PALETTE_COLS: u16 = 64;
/// The most rows a palette's box lists at once.
const PALETTE_LIST: usize = 10;

/// A row inside a palette's box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteRow {
    /// The filter typed.
    Query,
    /// This row of [`palette::entries`].
    Entry(usize),
    /// That the filter leaves no row.
    Empty,
    /// Why Enter did nothing.
    Error,
}

/// What a palette's box says when the filter leaves no row.
pub const NOTHING_MATCHES: &str = "nothing matches";

/// Where the palette's box lies, and what each row inside its border
/// shows: the filter, then up to 10 rows, scrolled to keep the pick in
/// them, or that none matches, then why Enter did nothing; in the top third
/// of the view. On a small screen the list gives up its rows first.
fn palette_box(model: &Model) -> Option<(Rect, Vec<(u16, PaletteRow)>)> {
    let open = model.palette()?;
    let n = palette::entries(model, open).len();
    let error = usize::from(open.error.is_some());
    let room = usize::from(box_rect(model.size, PALETTE_COLS, u16::MAX, true).height);
    let inside = room.saturating_sub(2);
    let listed = n.min(PALETTE_LIST).min(inside.saturating_sub(1 + error));
    let picked = palette::picked_row(model, open).unwrap_or(0);
    let first = (picked + 1)
        .saturating_sub(listed.max(1))
        .min(n.saturating_sub(listed));
    let mut shown = vec![PaletteRow::Query];
    if n == 0 {
        shown.push(PaletteRow::Empty);
    }
    shown.extend((first..first + listed).map(PaletteRow::Entry));
    if error > 0 {
        shown.push(PaletteRow::Error);
    }
    let wanted = u16::try_from(shown.len() + 2).unwrap_or(u16::MAX);
    let rect = box_rect(model.size, PALETTE_COLS, wanted, true);
    shown.truncate(usize::from(rect.height.saturating_sub(2)));
    let rows_at = shown.into_iter().zip(rect.y + 1..).map(|(row, y)| (y, row));
    Some((rect, rows_at.collect()))
}

/// Where the palette's box lies; nothing while none is open.
pub fn palette_rect(model: &Model) -> Rect {
    palette_box(model).map_or(Rect::ZERO, |(rect, _)| rect)
}

/// The rows inside the palette's box, each with the terminal row it is on.
pub fn palette_rows(model: &Model) -> Vec<(u16, PaletteRow)> {
    palette_box(model).map(|(_, rows)| rows).unwrap_or_default()
}

/// Where the palette's box lies now, and the entry each of its rows
/// shows, for a frame to note.
pub(crate) fn palette_drawn(model: &Model) -> Option<(Rect, Vec<(u16, palette::Entry)>)> {
    let (rect, rows) = palette_box(model)?;
    let entries = palette::entries(model, model.palette()?);
    let shown = (rows.into_iter())
        .filter_map(|(y, row)| match row {
            PaletteRow::Entry(at) => Some((y, entries.get(at)?.clone())),
            _ => None,
        })
        .collect();
    Some((rect, shown))
}

/// What lies at (`col`, `row`) inside the palette's box, if it is inside:
/// as the last frame drew it, or, before one, as it lies now.
fn palette_spot(model: &Model, col: u16, row: u16) -> Option<Spot> {
    let open = model.palette()?;
    let (rect, rows) = match &open.drawn {
        Some(drawn) => drawn.clone(),
        None => palette_drawn(model)?,
    };
    if !rect.contains(Position::new(col, row)) {
        return None;
    }
    let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
    let at = rows.into_iter().find(|(y, _)| *y == row).map(|(_, e)| e);
    Some(match at {
        Some(entry) if inner.contains(Position::new(col, row)) => Spot::Palette(entry),
        _ => Spot::PaletteBox,
    })
}

/// What a go to row says of a place, at its left and its right: its state
/// glyph, a project's that of its sessions or a session's `◆` with none,
/// and its labels from the root; a session's age while it is not idle.
pub fn place_row(model: &Model, path: &Path) -> (String, String) {
    let activity = model.activity(path);
    let glyph = match activity {
        Some(activity) => panel_glyph(model, activity),
        None if model.is_project(path) => model
            .rollup(path)
            .map_or(" ", |(rolled, _)| panel_glyph(model, rolled)),
        None => SESSION.trim_end(),
    };
    let age = match activity {
        Some(activity) if activity != Activity::Idle => {
            model.age(path).map(age_text).unwrap_or_default()
        }
        _ => String::new(),
    };
    (format!("{glyph} {}", palette::place_text(model, path)), age)
}

/// The rows of the key guide: a title row, and each key of the longest
/// group.
fn guide_rows() -> u16 {
    let longest = GROUPS
        .iter()
        .map(|g| COMMANDS.iter().filter(|c| c.group == *g).count())
        .max()
        .unwrap_or(0);
    u16::try_from(longest).unwrap_or(u16::MAX).saturating_add(1)
}

/// The columns of a group's key: its widest.
fn group_key_cols(group: Group) -> u16 {
    (COMMANDS.iter())
        .filter(|c| c.group == group)
        .map(|c| width(&key_name(c.key)))
        .max()
        .unwrap_or(0)
}

/// The columns a group's column of the guide needs: a blank, its keys, a
/// blank, its widest words and a blank.
fn group_cols(group: Group) -> u16 {
    let words = (COMMANDS.iter())
        .filter(|c| c.group == group)
        .map(|c| {
            if c.key == 'i' {
                width(INBOX_WIDEST)
            } else {
                width(c.word)
            }
        })
        .max()
        .unwrap_or(0);
    group_key_cols(group) + words + 3
}

/// Where the key guide would lie on a terminal of `size`: just above the
/// foot, the screen less a column each side, its border round a title row
/// and the longest group's rows.
fn guide_area(size: TermSize) -> Rect {
    let height = guide_rows() + 2;
    let y = size.rows.saturating_sub(1).saturating_sub(height);
    Rect::new(1, y, size.cols.saturating_sub(2), height)
}

/// Whether the key guide fits a terminal of `size`: between the tab line
/// and the foot, each group in a column of its own.
fn guide_fits(size: TermSize) -> bool {
    let area = guide_area(size);
    let column = area.width.saturating_sub(2) / 4;
    let needed = GROUPS.iter().map(|g| group_cols(*g)).max().unwrap_or(0);
    size.cols >= 3 && size.rows >= area.height + 2 && column >= needed
}

/// Where the key guide lies: after the prefix, while it fits; nothing
/// else.
pub fn guide_rect(model: &Model) -> Rect {
    if *model.mode() == Mode::Prefix && guide_fits(model.size) {
        guide_area(model.size)
    } else {
        Rect::ZERO
    }
}

/// Each group's title on the guide, with where it starts.
pub fn guide_titles(model: &Model) -> Vec<(Group, u16, u16)> {
    let rect = guide_rect(model);
    if rect.is_empty() {
        return Vec::new();
    }
    let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
    let column = inner.width / 4;
    (GROUPS.iter().zip(0..))
        .map(|(group, at)| (*group, inner.x + at * column + 1, inner.y))
        .collect()
}

/// Each key on the guide, with the row of cells it lies in: under its
/// group's title, in the order of [`COMMANDS`].
pub fn guide_items(model: &Model) -> Vec<(Rect, char)> {
    let rect = guide_rect(model);
    if rect.is_empty() {
        return Vec::new();
    }
    let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
    let column = inner.width / 4;
    let mut items = Vec::new();
    for (group, at) in GROUPS.iter().zip(0..) {
        let x = inner.x + at * column;
        let keys = COMMANDS.iter().filter(|c| c.group == *group);
        for (command, y) in keys.zip(inner.y + 1..) {
            items.push((Rect::new(x, y, group_cols(*group), 1), command.key));
        }
    }
    items
}

/// What a key on the guide is drawn as: its key in its group's key
/// columns, then its words, a blank before each.
pub fn guide_text(model: &Model, command: &Command) -> (String, String) {
    let cols = usize::from(group_key_cols(command.group));
    let key = key_name(command.key);
    let word = if command.key == 'i' {
        let count = model.unsorted().len();
        let shown = if count > 999 {
            "999+".to_string()
        } else {
            count.to_string()
        };
        format!("{} {shown}", command_word(model, command))
    } else {
        command_word(model, command).to_string()
    };
    (format!(" {key:<cols$}"), format!(" {word} "))
}

/// Where the menu a right click opened lies: at the mouse, its corner
/// there, moved left and up as far as it must to stay on the screen; as
/// wide as its longest words with a blank and the border each side, and a
/// row each item.
fn menu_box(model: &Model) -> Option<(Rect, usize)> {
    let menu = model.menu_open()?;
    let items = menu::menu_items(model, &menu.target);
    let error = menu.error.as_deref().map_or(0, width);
    let words = items
        .iter()
        .map(|(_, w)| width(w))
        .chain([error])
        .max()
        .unwrap_or(0);
    let TermSize { rows, cols } = model.size;
    let width = (words + 4).min(cols);
    let n = u16::try_from(items.len()).unwrap_or(u16::MAX);
    let said = u16::from(menu.error.is_some());
    let height = n.saturating_add(2 + said).min(rows);
    let x = menu.at.0.min(cols - width);
    let y = menu.at.1.min(rows - height);
    Some((Rect::new(x, y, width, height), items.len()))
}

/// The row the menu open says why it did nothing on, while it does and
/// the box has room for it.
pub fn menu_error_row(model: &Model) -> Option<u16> {
    let (rect, n) = menu_box(model)?;
    model.menu_open()?.error.as_ref()?;
    let y = rect.y + 1 + u16::try_from(n).ok()?;
    (y + 1 < rect.bottom()).then_some(y)
}

/// Where the menu open lies; nothing while none is.
pub fn menu_rect(model: &Model) -> Rect {
    menu_box(model).map_or(Rect::ZERO, |(rect, _)| rect)
}

/// Where the menu's box lies now, and the item each of its rows shows,
/// for a frame to note.
pub(crate) fn menu_drawn(model: &Model) -> Option<(Rect, Vec<(u16, menu::Do)>)> {
    let menu = model.menu_open()?;
    let items = menu::menu_items(model, &menu.target);
    let shown = (menu_rows(model).into_iter())
        .filter_map(|(y, at)| Some((y, items.get(at)?.0)))
        .collect();
    Some((menu_rect(model), shown))
}

/// What lies at (`col`, `row`) inside the menu's box, if it is inside: as
/// the last frame drew it, or, before one, as it lies now.
fn menu_spot(model: &Model, col: u16, row: u16) -> Option<Spot> {
    let open = model.menu_open()?;
    let (rect, rows) = match &open.drawn {
        Some(drawn) => drawn.clone(),
        None => menu_drawn(model)?,
    };
    if !rect.contains(Position::new(col, row)) {
        return None;
    }
    let inside = rect.inner(ratatui::layout::Margin::new(1, 1));
    let item = rows.into_iter().find(|(y, _)| *y == row).map(|(_, d)| d);
    Some(match item {
        Some(does) if inside.contains(Position::new(col, row)) => Spot::Menu(does),
        _ => Spot::MenuBox,
    })
}

/// The rows of the menu open, each the terminal row its item is on.
pub fn menu_rows(model: &Model) -> Vec<(u16, usize)> {
    let Some((rect, n)) = menu_box(model) else {
        return Vec::new();
    };
    let inside = usize::from(rect.height.saturating_sub(2));
    (rect.y + 1..).zip(0..n.min(inside)).collect()
}

/// A line of the empty view's card: its words, its keys, and the menu key
/// a click on it runs.
type CardLine = (&'static str, &'static str, char);

/// The card of an empty project's tab: a session first.
const PROJECT_CARD: &[CardLine] = &[
    ("new session", "Ctrl+Space a", 'a'),
    ("new project", "Ctrl+Space w", 'w'),
    ("find", "Ctrl+Space Space", ' '),
];
/// The card away from a project, where a session cannot go, while there is
/// none: a project first.
const ROOT_CARD: &[CardLine] = &[
    ("new project", "Ctrl+Space w", 'w'),
    ("find", "Ctrl+Space Space", ' '),
];
/// The card away from a project, while there are some: one found first.
const FIND_CARD: &[CardLine] = &[
    ("find", "Ctrl+Space Space", ' '),
    ("new project", "Ctrl+Space w", 'w'),
];
/// The least view the card is drawn in; a smaller one says its first
/// action on one line.
const CARD_ROOM: (u16, u16) = (30, 7);

/// Whether the tab shown draws nothing and hides nothing.
fn empty_view(model: &Model) -> bool {
    model.layout().is_none_or(|l| l.drawn.is_empty()) && model.hidden().is_empty()
}

/// The empty view's card: its title and its lines, a project's, or else
/// away from one a new project first while there is none and finding one
/// first while there are some; none while the tab shown draws or hides
/// something.
pub fn card_text(model: &Model) -> Option<(&'static str, &'static [CardLine])> {
    if !empty_view(model) {
        return None;
    }
    let in_project = model.shown().and_then(|t| model.project_of(t)).is_some();
    Some(if in_project {
        (" no sessions here yet ", PROJECT_CARD)
    } else if model.projects().is_empty() {
        (" no projects yet ", ROOT_CARD)
    } else {
        (" nothing here yet ", FIND_CARD)
    })
}

/// Where the card lies: centred in the view, as wide as its widest line,
/// words and keys two apart, with a blank and the border each side, or its
/// title; a blank row above and below its lines. None in a view under 30
/// by 7.
fn card_box(model: &Model) -> Option<(Rect, &'static [CardLine])> {
    let (title, lines) = card_text(model)?;
    let area = model.area();
    let (cols, rows) = (area.cols.get(), area.rows.get());
    if cols < CARD_ROOM.0 || rows < CARD_ROOM.1 {
        return None;
    }
    let widest = (lines.iter())
        .map(|(words, keys, _)| width(words) + 2 + width(keys))
        .max()
        .unwrap_or(0);
    let wide = (widest + 4).max(width(title) + 2).min(cols);
    let n = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let high = (n + 4).min(rows);
    let x = area.col + (cols - wide) / 2;
    let y = area.row + (rows - high) / 2;
    Some((Rect::new(x, y, wide, high), lines))
}

/// Where the empty view's card lies; nothing while there is none.
pub fn card_rect(model: &Model) -> Rect {
    card_box(model).map_or(Rect::ZERO, |(rect, _)| rect)
}

/// Each line of the card with the row it is on and the key it runs.
pub fn card_lines(model: &Model) -> Vec<(u16, char)> {
    let Some((rect, lines)) = card_box(model) else {
        return Vec::new();
    };
    (rect.y + 2..)
        .zip(lines.iter().map(|(_, _, key)| *key))
        .collect()
}

/// The groups of the menu, in the order the guide and the sheet show them.
pub const GROUPS: [Group; 4] = [Group::Make, Group::GoTo, Group::Pane, Group::View];

/// The keys sheet: a row of each key and its words, under the heading of
/// its section, a heading a row with no words and a blank row before each
/// section but the first. Built from the lists the foot uses and from
/// [`COMMANDS`], so it says what the keys do.
pub fn help_lines(model: &Model) -> Vec<(String, String)> {
    let mut lines: Vec<(String, String)> = Vec::new();
    let row = |key: &str, words: &str| (key.to_string(), words.to_string());
    // A key named twice in one section, as the two forms share some, is
    // listed once there; another section lists it again.
    let section = |lines: &mut Vec<(String, String)>, heading: &str, items: &[Item]| {
        if !lines.is_empty() {
            lines.push(row("", ""));
        }
        lines.push(row(heading, ""));
        let mut listed: Vec<(String, String)> = Vec::new();
        for item in items {
            let line = row(item.key, item.does);
            if !listed.contains(&line) {
                listed.push(line);
            }
        }
        lines.extend(listed);
    };
    let needed: Vec<Item> = WORK_ITEMS.iter().filter(|i| !i.optional).copied().collect();
    section(&mut lines, "while working", &needed);
    lines.push(row("Alt+arrows", "move focus"));
    section(&mut lines, "menu", MENU_FOOT_ITEMS);
    for group in GROUPS {
        lines.push(row(group.title(), ""));
        let keys = COMMANDS.iter().filter(|c| c.group == group);
        lines.extend(keys.map(|c| (key_name(c.key), command_word(model, c).to_string())));
    }
    section(&mut lines, "panel", PANEL_ITEMS);
    section(&mut lines, "arrange", ARRANGE_ITEMS);
    section(&mut lines, "resize", RESIZE_ITEMS);
    section(&mut lines, "a line", LINE_ITEMS);
    let form: Vec<Item> = [SESSION_FORM_ITEMS, PROJECT_FORM_ITEMS].concat();
    section(&mut lines, "the form", &form);
    section(&mut lines, "the inbox", INBOX_ITEMS);
    section(&mut lines, "a confirmation", CONFIRM_ITEMS);
    section(&mut lines, "a palette", PALETTE_ITEMS);
    section(&mut lines, "the keys sheet", HELP_ITEMS);
    section(&mut lines, "the mouse", MOUSE_ITEMS);
    lines
}

/// Where the keys sheet lies while it is open: the rows between the tab
/// line and the foot, less a column each side, or the whole screen when it
/// is too small for that.
pub fn help_rect(model: &Model) -> Rect {
    if matches!(model.mode(), Mode::Help { .. }) {
        help_area(model.size)
    } else {
        Rect::ZERO
    }
}

/// Where the keys sheet lies on a terminal of `size`.
fn help_area(size: TermSize) -> Rect {
    let TermSize { rows, cols } = size;
    let (top, room) = if rows >= 5 { (1, rows - 2) } else { (0, rows) };
    let (left, width) = if cols >= 3 { (1, cols - 2) } else { (0, cols) };
    Rect::new(left, top, width, room)
}

/// The furthest the keys sheet scrolls on this terminal: its last row at
/// the bottom of its box.
pub fn help_last(model: &Model) -> u16 {
    let inside = help_area(model.size).height.saturating_sub(2);
    u16::try_from(help_lines(model).len())
        .unwrap_or(u16::MAX)
        .saturating_sub(inside)
}

/// What lies at a column and row of the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    /// A tab on the tab line.
    Tab(Path),
    /// The fold mark of a panel row.
    Fold(Path),
    /// The rest of a panel row.
    Row(Path),
    /// The panel's summary line.
    Summary,
    /// A foot item.
    Foot(Press),
    /// A process's area.
    Pane(Path),
    /// The border of a floating process.
    Border(Path),
    /// A line between tiled panes.
    Line(Edge),
    /// The form's box, over what it covers.
    Form(FormSpot),
    /// The entry the palette open drew on this row.
    Palette(palette::Entry),
    /// The rest of the palette's box.
    PaletteBox,
    /// The keys sheet.
    HelpBox,
    /// A key on the key guide.
    Guide(char),
    /// The item the menu open drew on this row.
    Menu(menu::Do),
    /// The rest of the menu's box.
    MenuBox,
    /// The panel below its rows.
    PanelSpace,
    /// A line of the empty view's card.
    Card(char),
    /// Nothing that answers.
    Nothing,
}

/// Whether a box is open over the view: the form, a palette, the keys
/// sheet or a menu, under which the card takes no press.
fn box_open(model: &Model) -> bool {
    matches!(
        model.mode(),
        Mode::Form(_) | Mode::Palette(_) | Mode::Help { .. } | Mode::Menu(_)
    )
}

/// What lies at (`col`, `row`). Each thing answers where it is drawn, so a
/// float answers over what it covers.
pub fn spot(model: &Model, col: u16, row: u16) -> Spot {
    let at = Position::new(col, row);
    let area = model.area();
    // A box over the view first: on a terminal too short to keep it off
    // the foot row it is drawn there, and answers there.
    if let Some(at) = form_spot(model, col, row) {
        return Spot::Form(at);
    }
    if let Some(at) = palette_spot(model, col, row) {
        return at;
    }
    if help_rect(model).contains(at) {
        return Spot::HelpBox;
    }
    if let Some(at) = menu_spot(model, col, row) {
        return at;
    }
    if row + 1 == model.size.rows {
        let item = foot(model, model.size.cols)
            .into_iter()
            .find(|p| (p.x..p.x.saturating_add(p.width)).contains(&col));
        return item.map_or(Spot::Nothing, |p| Spot::Foot(p.item.press));
    }
    // The guide is drawn over the card.
    if guide_rect(model).contains(at) {
        let key = guide_items(model)
            .into_iter()
            .find(|(cell, _)| cell.contains(at));
        return key.map_or(Spot::Nothing, |(_, key)| Spot::Guide(key));
    }
    // The inbox screen lies over the panes and the card; only its foot
    // answers.
    if model.inbox_shown() && row != 0 && col >= model.panel_width() {
        return Spot::Nothing;
    }
    let card = card_rect(model).inner(ratatui::layout::Margin::new(1, 1));
    if !box_open(model)
        && let Some((_, key)) = (card_lines(model).into_iter()).find(|(y, _)| *y == row)
        && card.contains(at)
    {
        return Spot::Card(key);
    }
    if row == 0 && area.row == 1 {
        if not_shown(model).is_some_and(|(_, x)| col >= x) {
            return Spot::Nothing;
        }
        let tab = tabs(model)
            .into_iter()
            .find(|(_, x, cols)| (*x..x.saturating_add(*cols)).contains(&col));
        return tab.map_or(Spot::Nothing, |(path, ..)| Spot::Tab(path));
    }
    let panel = model.panel_width();
    if col + 1 < panel {
        let shown = panel_rows(model);
        let entry = shown.get(usize::from(row.saturating_sub(area.row)));
        let (path, depth) = match entry {
            Some(PanelLine::Row(path, depth)) => (path, depth),
            Some(PanelLine::Detail(path, ..)) => return Spot::Row(path.clone()),
            // Only while someone needs the user: `Jump` has somewhere to go.
            Some(PanelLine::Summary) if model.needing().0 > 0 => return Spot::Summary,
            None if row >= area.row => return Spot::PanelSpace,
            _ => return Spot::Nothing,
        };
        let folds = !model.children(path).is_empty();
        return if folds && fold_mark(*depth).contains(&col) {
            Spot::Fold(path.clone())
        } else {
            Spot::Row(path.clone())
        };
    }
    let Some(layout) = model.layout() else {
        return Spot::Nothing;
    };
    let (tiled, floating) = layout
        .drawn
        .split_at(layout.drawn.len().saturating_sub(layout.floating));
    for (path, inside) in floats_on_top(model, floating) {
        if rect(inside).contains(at) {
            return Spot::Pane(path.clone());
        }
        if float_frame(model, inside).0.contains(at) {
            return Spot::Border(path.clone());
        }
    }
    if let Some((path, _)) = tiled.iter().find(|(_, inside)| rect(inside).contains(at)) {
        return Spot::Pane(path.clone());
    }
    model
        .edges()
        .into_iter()
        .find(|edge| on_edge(edge, col, row))
        .map_or(Spot::Nothing, Spot::Line)
}

/// Whether the cell at (`col`, `row`) is on `edge`.
fn on_edge(edge: &Edge, col: u16, row: u16) -> bool {
    let (at, along) = if edge.across { (col, row) } else { (row, col) };
    at == edge.at && (edge.from..edge.from.saturating_add(edge.len)).contains(&along)
}
