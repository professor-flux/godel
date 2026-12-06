//! `start` and `step`: the frontend as a state machine. Pure: time arrives only
//! as `Input::Tick`, and every call, attach and exit is an `Effect`.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::num::NonZeroU16;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use mux::{
    Activity, Area, Arrangement, Direction, Layout, Sides, View, drag, float, hide, is_news,
    move_pane, nudge, resize, stretch, tile,
};
use wire::{Fault, Name, Path, Segment, Topic};
use workspaces::calls::fault;
use workspaces::{
    Command, Error, Event, Folder, Kind, Label, MAX_COLS, MAX_ROWS, Output, Process, Project,
    Refused, Size, Status,
};

use super::chrome::{
    self, FormSpot, MENU_ITEMS, PanelLine, Press, Spot, panel_rows, screen_top, spot,
};
use super::encode::{Modes, asks_for, encode_key, encode_mouse, encode_paste};
use super::form::{self, FormField, Outcome};
use super::menu::{self, Do, Target};
use super::model::{
    Agent, Claim, Effect, Field, Grip, Held, Input, Mode, Model, Op, PREFIX, Pane, PaneState,
    Reply, Retry, Selection, Stated, TermSize, Toast, Tree, Wait, signed, viewed_arrangement,
};
use super::palette::{self, Entry, PaletteKind};

/// godel's own words: the parts' names and its commands', which no view takes.
const PARTS: [&str; 10] = [
    "hub",
    "workspaces",
    "mux",
    "bridge",
    "daemon",
    "board",
    "install",
    "guide",
    "view",
    "screen",
];
/// The first wait before a lost stream is made again, in milliseconds.
const FIRST_WAIT: u64 = 100;
/// The longest wait.
const LAST_WAIT: u64 = 5000;
/// The rows one notch of the wheel moves.
const NOTCH: usize = 3;

/// What a new session of `agent` runs: the bridge, which becomes the agent.
fn session_command(agent: Agent) -> Command {
    Command::new("godel").arg("bridge").arg(agent.name())
}

/// The frontend of view `name` on a terminal of `size`, or why it cannot start.
pub fn start(
    name: &str,
    godel_path_set: bool,
    size: TermSize,
    opened: Folder,
) -> Result<(Model, Vec<Effect>), String> {
    if godel_path_set {
        return Err("godel runs its views outside godel, and GODEL_PATH is set".into());
    }
    if PARTS.contains(&name) {
        return Err(format!("{name} is godel's own word, not a view"));
    }
    let name = Segment::new(name).map_err(|_| format!("{name:?} is not a view name"))?;
    let effects = vec![
        Effect::Call(Op::WatchView),
        Effect::Call(Op::WatchTree),
        Effect::Call(Op::WatchStatus),
        Effect::Call(Op::WatchInbox),
    ];
    Ok((Model::new(name, size, opened), effects))
}

/// Why the frontend exits when a daemon of another build answers.
const MISMATCHED: &str =
    "a godel daemon of another build answered: restart the daemon, then run godel again";

/// The model after `input`, and what the edges are to do.
pub fn step(mut model: Model, input: Input) -> (Model, Vec<Effect>) {
    let mut fx = Vec::new();
    let mut lays_out = true;
    // The user typing, pasting, using the mouse or resizing the terminal makes
    // this frontend the one in use, which sets every drawn process's size.
    let in_use = matches!(
        input,
        Input::Key(_) | Input::Mouse(_) | Input::Paste(_) | Input::Resized(_)
    );
    match input {
        Input::Key(key) => {
            clear_error(&mut model);
            model.selection = None;
            let laid = model.laid();
            on_key(&mut model, key, &mut fx);
            // A key that changes the mode, the zoom or the arrangement lets go
            // of a line or a border, even if a later one puts it back.
            if matches!(model.grip, Some(Grip::Line(..) | Grip::Float(..))) && model.laid() != laid
            {
                model.grip = None;
            }
        }
        Input::Mouse(mouse) => on_mouse(&mut model, mouse, &mut fx),
        Input::Paste(text) => on_paste(&mut model, &text, &mut fx),
        Input::Resized(size) => {
            model.size = size;
            // The sheet scrolls no further than its end on the new size.
            if let Mode::Help { scroll } = model.mode {
                model.mode = Mode::Help {
                    scroll: scroll.min(chrome::help_last(&model)),
                };
            }
        }
        Input::Output(path, output) => {
            lays_out = false;
            on_output(&mut model, &path, output);
        }
        Input::Watched(event) => {
            // The panel's selection stays on its row, which a change, a
            // rename's included, may move.
            let selected = model.rows().get(model.panel.selected).cloned();
            on_watched(&mut model, event, &mut fx);
            settle_statuses(&mut model);
            if let Some(at) = selected.and_then(|row| model.rows().iter().position(|r| *r == row)) {
                model.panel.selected = at;
            }
        }
        Input::Viewed(view) => {
            model.retries.remove(&Held::View);
            reached(&mut model, "the mux");
            if view.tabs().is_empty() {
                fx.push(Effect::Call(Op::Open(Path::root())));
            }
            adopt(&mut model, view);
            // A view of one of this frontend's asks is that ask's own: it and
            // those before it are done, and once the newest is, so is the
            // ask. Another's view with no call out stands; with one, it may
            // be overtaken; see `arrange_answered`.
            let overtaken = &mut model.overtaken;
            model.arranging.retain(|tab, asked| {
                let viewed = viewed_arrangement(&model.view, tab);
                match asked.iter().position(|a| a.as_ref() == viewed) {
                    Some(at) => {
                        asked.drain(..=at);
                        !asked.is_empty()
                    }
                    None if model.unanswered.contains_key(tab) => {
                        overtaken.insert(tab.clone());
                        true
                    }
                    None => false,
                }
            });
            model
                .overtaken
                .retain(|tab| model.arranging.contains_key(tab));
        }
        Input::Heard(event) => {
            lays_out = false;
            on_heard(&mut model, event);
        }
        Input::Inbox(event) => {
            lays_out = false;
            // The row selected stays on its item, which a new one may move.
            let selected = selected_item(&model);
            on_inbox(&mut model, event);
            keep_selected(&mut model, selected);
        }
        Input::Answer(op, reply) => on_answer(&mut model, op, reply, &mut fx),
        Input::Lost(held) => {
            lays_out = false;
            lose(&mut model, held, None, &mut fx);
        }
        Input::Mismatched => {
            fx.push(Effect::Exit(Some(MISMATCHED.into())));
            return (model, fx);
        }
        Input::Listed {
            dir,
            start,
            real,
            entries,
        } => {
            lays_out = false;
            let mode = std::mem::replace(&mut model.mode, Mode::Work);
            let want = form::Want { dir, start };
            model.mode = match mode {
                Mode::Form(open) => Mode::Form(form::listed(&model, open, want, real, entries)),
                other => other,
            };
        }
        Input::Drew => {
            // Nothing changes on screen, so nothing is drawn again.
            drew(&mut model);
            return (model, fx);
        }
        Input::Tick(now) => {
            model.now = now;
            on_tick(&mut model, now, &mut fx);
            model.flashes.retain(|_, until| *until > now);
            model.toast.take_if(|toast| toast.until <= now);
            // A wake due is what shows with time: drawn again.
            if model.woken.is_some_and(|due| due <= now) {
                model.woken = None;
                fx.push(Effect::Draw);
            }
            wake(&mut model, &mut fx);
            return (model, fx);
        }
    }
    ask_listing(&mut model, &mut fx);
    unclaim_shown(&mut model);
    if lays_out {
        sync(&mut model, in_use, &mut fx);
    }
    if !model.news.is_empty() {
        let news = std::mem::take(&mut model.news);
        toast_news(&mut model, &news);
        fx.push(Effect::Notify(nudge_text(&model, &news)));
    }
    for path in std::mem::take(&mut model.fetching) {
        fx.push(Effect::Call(Op::LatestReport(path)));
    }
    look(&mut model);
    fx.push(Effect::Draw);
    wake(&mut model, &mut fx);
    (model, fx)
}

/// Notes what the frame just drawn shows in a box open: the palette's
/// entries and the menu's items, each on its row, for a click to read.
fn drew(model: &mut Model) {
    let palette = chrome::palette_drawn(model);
    let menu = chrome::menu_drawn(model);
    match &mut model.mode {
        Mode::Palette(open) => open.drawn = palette,
        Mode::Menu(open) => open.drawn = menu,
        _ => {}
    }
}

/// Drops the claims of the makes and starts the tree now shows, which hold
/// their labels from here.
fn unclaim_shown(model: &mut Model) {
    let Model { claimed, tree, .. } = model;
    claimed.retain(|claim| {
        let shown = |path: &Path, of: &Label| path.parent() == claim.parent && *of == claim.label;
        !(tree.processes.iter()).any(|(path, p)| shown(path, &p.label))
            && !(tree.projects.iter()).any(|(path, p)| shown(path, &p.label))
    });
}

/// Asks the edges for the listing the open form wants, when it is not the
/// one asked last.
fn ask_listing(model: &mut Model, fx: &mut Vec<Effect>) {
    if let Mode::Form(open) = &model.mode {
        let mut open = open.clone();
        if let Some((dir, start)) = form::ask(model, &mut open) {
            fx.push(Effect::List { dir, start });
        }
        model.mode = Mode::Form(open);
    }
}

/// How long a row flashes after it changes, in milliseconds.
const FLASH_MS: u64 = 1500;
/// How long a toast shows, in milliseconds.
const TOAST_MS: u64 = 4000;

/// The row of `path` flashes from now.
fn flash(model: &mut Model, path: &Path) {
    model
        .flashes
        .insert(path.clone(), model.now.saturating_add(FLASH_MS));
}

/// `text` toasts from now, in place of any toast before; `about` is the
/// session whose news it is.
fn toast(model: &mut Model, text: String, about: Option<Path>) {
    let until = model.now.saturating_add(TOAST_MS);
    model.toast = Some(Toast { text, until, about });
}

/// The step's news toasts, as the nudge tells it, but for the sessions drawn
/// as a pane in the tab shown, which the user sees; of several, the last.
fn toast_news(model: &mut Model, news: &[(Path, Activity)]) {
    let drawn = model.layout().map(|l| l.drawn).unwrap_or_default();
    let told = news
        .iter()
        .rev()
        .find(|(path, _)| !drawn.iter().any(|(d, _)| d == path));
    let Some((path, activity)) = told else {
        return;
    };
    let name = model.label_of(path);
    let text = match (activity, model.waiting_on(path)) {
        (Activity::Waiting, Some(tool)) => format!("{name} asks: {tool}"),
        (Activity::Done, _) => format!("{name} finished"),
        (Activity::Failed, _) => format!("{name} failed"),
        (other, _) => format!("{name} {}", other.words()),
    };
    toast(model, text, Some(path.clone()));
}

/// The toast of a process started: a session's says its agent, the word
/// after `godel bridge`, and its folder.
fn started_text(model: &Model, process: &Process) -> String {
    let label = &process.label;
    if process.kind != Kind::Session {
        return format!("started {label}");
    }
    let command = &process.command;
    let agent = match command.args() {
        [bridge, agent, ..] if command.program() == "godel" && bridge == "bridge" => agent,
        _ => command.program(),
    };
    let folder = model.tilde(&process.folder);
    format!("started {label} \u{b7} {agent} \u{b7} {folder}")
}

/// An hour, in milliseconds: an age this old changes its text each hour.
const HOUR: u64 = 3_600_000;
/// A day, in milliseconds: an age this old changes its text each day.
const DAY: u64 = 24 * HOUR;

/// How long until something the panel shows changes with time: a frame of
/// the spinner while a shown row is working, else until the youngest shown
/// age's text changes; none while nothing shown does. A
/// row is shown while the panel is and the row is among its lines that fit.
pub(crate) fn wake_after(model: &Model) -> Option<u64> {
    let ends = |until: u64| until.saturating_sub(model.now);
    let mut soonest: Option<u64> = model.toast.as_ref().map(|t| t.until).map(ends);
    if model.panel_width() == 0 {
        return soonest.filter(|ms| *ms > 0);
    }
    for line in panel_rows(model) {
        let PanelLine::Row(path, _) = line else {
            continue;
        };
        let spins = model.activity(&path) == Some(Activity::Working)
            || model.is_project(&path)
                && model
                    .rollup(&path)
                    .is_some_and(|(a, _)| a == Activity::Working);
        let ages = model.activity(&path).is_some_and(|a| a != Activity::Idle);
        let flash = model.flash_end(&path).map(ends);
        let ms = if spins {
            Some(mux::SPIN_MS)
        } else if ages {
            model.age(&path).map(|age| match age {
                0..5000 => 5000 - age,
                5000..60_000 => 1000 - age % 1000,
                60_000..HOUR => 60_000 - age % 60_000,
                HOUR..DAY => HOUR - age % HOUR,
                _ => DAY - age % DAY,
            })
        } else {
            None
        };
        for ms in [ms, flash] {
            soonest = match (soonest, ms) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
    }
    soonest.filter(|ms| *ms > 0)
}

/// Asks for a tick when something shown changes with time, unless a wake
/// due no later is already asked.
fn wake(model: &mut Model, fx: &mut Vec<Effect>) {
    let Some(ms) = wake_after(model) else {
        return;
    };
    let at = model.now.saturating_add(ms);
    if model.woken.is_some_and(|due| due > model.now && due <= at) {
        return;
    }
    model.woken = Some(at);
    fx.push(Effect::Wake(ms));
}

/// The size a process in `area` is asked to have: the area's, clamped to
/// workspaces' bounds; always one, since an area has a row and a column.
fn size_of(area: &Area) -> Option<Size> {
    Size::new(area.rows.get().min(MAX_ROWS), area.cols.get().min(MAX_COLS))
}

/// A watch's part unreached stays said until the watch is back; what the
/// last action did is said until the next key or press.
fn clear_error(model: &mut Model) {
    model.note = None;
    if !model.error.as_ref().is_some_and(|e| is_unreached(e)) {
        model.error = None;
    }
}

fn is_prefix(key: &KeyEvent) -> bool {
    key.code == PREFIX.code && key.modifiers == PREFIX.modifiers
}

/// The process in focus, when it takes input: running, not exited or saved.
fn focus_taking_input(model: &Model) -> Option<Path> {
    let focus = model.focus()?;
    let pane = model.screens.get(focus)?;
    matches!(pane.state, PaneState::Live | PaneState::Stale).then(|| focus.clone())
}

fn modes(model: &Model, path: &Path) -> Modes {
    model
        .screens
        .get(path)
        .map(|p| Modes::from(p.parser.screen()))
        .unwrap_or_default()
}

fn send(model: &mut Model, bytes: impl FnOnce(Modes) -> Option<Vec<u8>>, fx: &mut Vec<Effect>) {
    if let Some(path) = focus_taking_input(model)
        && let Some(bytes) = bytes(modes(model, &path))
    {
        fx.push(Effect::Call(Op::Send { path, bytes }));
    }
    follow(model);
}

/// What the user sends a pane brings its view back to the live screen.
fn follow(model: &mut Model) {
    if let Some(focus) = model.focus().cloned()
        && let Some(pane) = model.screens.get_mut(&focus)
    {
        pane.parser.screen_mut().set_scrollback(0);
    }
}

fn on_key(model: &mut Model, key: KeyEvent, fx: &mut Vec<Effect>) {
    if key.kind == KeyEventKind::Release {
        return;
    }
    match std::mem::replace(&mut model.mode, Mode::Work) {
        Mode::Work if is_prefix(&key) => open_menu(model),
        Mode::Work => match alt_arrow(&key) {
            Some(direction) => move_focus(model, direction),
            None => send(model, |m| encode_key(&key, m), fx),
        },
        Mode::Prefix if is_prefix(&key) => send(model, |m| encode_key(&key, m), fx),
        Mode::Prefix => in_menu(model, &key, fx),
        Mode::Inbox { selected } => in_inbox(model, selected, &key, fx),
        Mode::Line(Field::SendTo { selected }, _) if key.code == KeyCode::Esc => {
            model.mode = Mode::Inbox { selected };
        }
        Mode::InPanel => in_panel(model, &key, fx),
        Mode::Arrange => in_arrange(model, &key, fx),
        Mode::Resize => in_resize(model, &key, fx),
        Mode::Form(open) => in_form(model, open, &key, fx),
        Mode::Line(field, mut text) => match key.code {
            KeyCode::Enter => line_done(model, field, &text, fx),
            KeyCode::Esc => {}
            KeyCode::Backspace => {
                text.pop();
                model.mode = Mode::Line(field, text);
            }
            KeyCode::Char(c) if !key.modifiers.intersects(!KeyModifiers::SHIFT) => {
                text.push(c);
                model.mode = Mode::Line(field, text);
            }
            _ => model.mode = Mode::Line(field, text),
        },
        // The prefix is no key of a box over the view.
        Mode::Palette(open) if is_prefix(&key) => model.mode = Mode::Palette(open),
        Mode::Palette(open) => {
            let outcome = palette::key(model, open, &key);
            palette_done(model, outcome, fx);
        }
        Mode::Help { scroll } => in_help(model, scroll, &key),
        Mode::Menu(menu) if is_prefix(&key) => model.mode = Mode::Menu(menu),
        Mode::Menu(menu) => {
            let outcome = menu::key(model, menu, &key);
            menu_done(model, outcome, fx);
        }
        Mode::Confirm(list) => {
            if key.code == KeyCode::Char('y')
                && key.modifiers == KeyModifiers::NONE
                && let Some(path) = list.first()
            {
                fx.push(Effect::Call(Op::End(path.clone())));
            }
        }
    }
}

fn open_menu(model: &mut Model) {
    model.menu = 0;
    model.mode = Mode::Prefix;
}

/// What a key or a click in a palette left: it stays open, is cancelled,
/// or what it picked is gone to or run.
fn palette_done(model: &mut Model, outcome: palette::Outcome, fx: &mut Vec<Effect>) {
    match outcome {
        palette::Outcome::Open(open) => model.mode = Mode::Palette(open),
        palette::Outcome::Closed => model.mode = Mode::Work,
        palette::Outcome::Run(Entry::Place(path)) => choose_row(model, path, fx),
        palette::Outcome::Run(Entry::Command(c)) => {
            model.mode = Mode::Work;
            action(model, c, fx);
        }
    }
}

/// A key on the keys sheet: the arrows scroll it, as far as its ends, and
/// Esc, `q` or `?` close it; the prefix and every other key are dropped.
fn in_help(model: &mut Model, scroll: u16, key: &KeyEvent) {
    model.mode = match key.code {
        KeyCode::Esc | KeyCode::Char('q' | '?') => Mode::Work,
        KeyCode::Up => Mode::Help {
            scroll: scroll.saturating_sub(1),
        },
        KeyCode::Down => Mode::Help {
            scroll: scroll.saturating_add(1).min(chrome::help_last(model)),
        },
        _ => Mode::Help { scroll },
    };
}

/// Whether a box over the view is open: Ctrl+Space is no key of it, and a
/// press outside it closes it.
fn overlay_open(model: &Model) -> bool {
    matches!(
        model.mode,
        Mode::Palette(_) | Mode::Help { .. } | Mode::Menu(_)
    )
}

/// Whether `at` is on the box over the view.
fn on_overlay(at: &Spot) -> bool {
    matches!(
        at,
        Spot::Palette(_) | Spot::PaletteBox | Spot::HelpBox | Spot::Menu(_) | Spot::MenuBox
    )
}

/// What a key or a click in a menu left: it stays open, is closed, or its
/// item runs.
fn menu_done(model: &mut Model, outcome: menu::Outcome, fx: &mut Vec<Effect>) {
    match outcome {
        menu::Outcome::Open(open) => model.mode = Mode::Menu(open),
        menu::Outcome::Closed => model.mode = Mode::Work,
        menu::Outcome::Run(target, does) => {
            model.mode = Mode::Work;
            run_menu(model, target, does, fx);
        }
    }
}

/// What a right click at `at` opens a menu on: a panel row, a tab, a
/// float's border, a pane whose process does not ask for this press, or
/// the panel below its rows; nothing while a mode waits, sizes or the mouse
/// grips something.
fn menu_target(model: &Model, at: &Spot, mouse: &MouseEvent) -> Option<Target> {
    let plain = matches!(model.mode, Mode::Work | Mode::Prefix | Mode::InPanel);
    if !plain || model.grip.is_some() {
        return None;
    }
    match at {
        Spot::Row(path) | Spot::Fold(path) => Some(Target::Row(path.clone())),
        Spot::Tab(tab) => Some(Target::Tab(tab.clone())),
        Spot::Border(path) => Some(Target::Pane(path.clone())),
        Spot::Pane(path) if !asks(model, path, mouse) => Some(Target::Pane(path.clone())),
        Spot::PanelSpace => Some(Target::Panel),
        _ => None,
    }
}

/// An item of a menu run on what it was opened on, as its key does: a
/// pane's on that pane, given focus first, and a row's on that row,
/// selected first.
fn run_menu(model: &mut Model, target: Target, does: Do, fx: &mut Vec<Effect>) {
    if let (Target::Pane(pane), Some(tab)) = (&target, model.shown.clone()) {
        model.focus.insert(tab, pane.clone());
    }
    // A row's item selects the row, as a click on it does.
    if let Target::Row(row) = &target
        && let Some(selected) = model.rows().iter().position(|p| p == row)
    {
        model.panel.selected = selected;
    }
    let tab = model.shown.clone();
    match (does, target) {
        (Do::Open, Target::Row(row)) => choose_row(model, row, fx),
        (Do::Rename, Target::Row(path) | Target::Tab(path) | Target::Pane(path))
            if !path.is_root() =>
        {
            ask_rename(model, path);
        }
        (Do::NewSession, Target::Row(project)) => {
            model.mode = Mode::Form(form::session_form(model, project));
        }
        (Do::Fold, Target::Row(row)) => toggle_fold(model, row),
        (Do::End, Target::Row(path) | Target::Pane(path)) => confirm_end(model, &path),
        (Do::CloseTab, Target::Tab(tab)) => fx.push(Effect::Call(Op::Close(tab))),
        (Do::Zoom, Target::Pane(_)) => action(model, 'z', fx),
        (Do::RunAgain, Target::Pane(_)) => action(model, 'r', fx),
        (Do::FloatOrTile, Target::Pane(pane)) => {
            if let Some(tab) = tab {
                model.zoomed.remove(&tab);
                float_or_tile(model, &tab, &pane, fx);
            }
        }
        (Do::Hide, Target::Pane(pane)) => {
            if let Some(tab) = tab {
                model.zoomed.remove(&tab);
                hide_pane(model, &tab, &pane, fx);
            }
        }
        (Do::NewProject, _) => action(model, 'w', fx),
        _ => {}
    }
}

/// A key in the menu: the arrows walk it and Enter does the item they are on,
/// or a letter does its item. Any other key cancels.
fn in_menu(model: &mut Model, key: &KeyEvent, fx: &mut Vec<Effect>) {
    let n = MENU_ITEMS.len();
    match key.code {
        KeyCode::Left | KeyCode::Up => {
            model.menu = (model.menu + n - 1) % n;
            model.mode = Mode::Prefix;
        }
        KeyCode::Right | KeyCode::Down => {
            model.menu = (model.menu + 1) % n;
            model.mode = Mode::Prefix;
        }
        KeyCode::Enter => {
            if let Some(Press::Action(c)) = MENU_ITEMS.get(model.menu).map(|i| i.press) {
                action(model, c, fx);
            }
        }
        // Shift, as a terminal may report it with `:` or `?`.
        KeyCode::Char(c) if !key.modifiers.intersects(!KeyModifiers::SHIFT) => {
            action(model, c, fx);
        }
        _ => {}
    }
}

/// The direction of an arrow held with Alt and no other modifier.
fn alt_arrow(key: &KeyEvent) -> Option<Direction> {
    (key.modifiers == KeyModifiers::ALT)
        .then(|| direction(key.code))
        .flatten()
}

/// Gives focus to the nearest pane in `direction`, sharing the most of its
/// edge; from the leftmost pane, left is the panel, when it is shown.
fn move_focus(model: &mut Model, direction: Direction) {
    let layout = model.layout_with(None);
    let (Some(layout), Some(tab), Some(focus)) =
        (layout, model.shown.clone(), model.focus().cloned())
    else {
        return;
    };
    let Some(from) = area_of(&layout, &focus) else {
        return;
    };
    let span = |at: u16, size: NonZeroU16| (at, at + size.get());
    let (across, down) = (span(from.col, from.cols), span(from.row, from.rows));
    let shared = |a: (u16, u16), b: (u16, u16)| a.1.min(b.1).saturating_sub(a.0.max(b.0));
    let next = layout
        .drawn
        .iter()
        .filter(|(path, _)| *path != focus)
        .filter_map(|(path, area)| {
            let (cols, rows) = (span(area.col, area.cols), span(area.row, area.rows));
            let (gap, edge) = match direction {
                Direction::Left => (across.0.checked_sub(cols.1)?, shared(rows, down)),
                Direction::Right => (cols.0.checked_sub(across.1)?, shared(rows, down)),
                Direction::Up => (down.0.checked_sub(rows.1)?, shared(cols, across)),
                Direction::Down => (rows.0.checked_sub(down.1)?, shared(cols, across)),
            };
            (edge > 0).then_some((gap, Reverse(edge), path))
        })
        .min();
    match next {
        Some((_, _, path)) => {
            model.focus.insert(tab, path.clone());
        }
        None if direction == Direction::Left && model.panel.shown => enter_panel(model),
        None => {}
    }
}

fn enter_panel(model: &mut Model) {
    model.panel.shown = true;
    model.panel.selected = shown_row(model);
    model.mode = Mode::InPanel;
}

/// What the mouse did. A press answers where it lands; a drag and a release
/// follow the press that began them, wherever they land.
fn on_mouse(model: &mut Model, mouse: MouseEvent, fx: &mut Vec<Effect>) {
    let waiting = matches!(
        model.mode,
        Mode::Line(..) | Mode::Confirm(_) | Mode::Form(_)
    ) || overlay_open(model);
    match mouse.kind {
        MouseEventKind::Down(button) => {
            // Read from the frame the user clicked, which an error may have
            // laid out.
            let at = spot(model, mouse.column, mouse.row);
            // A press outside a box over the view closes it; the left
            // button's does only that, another's is then what it is.
            if overlay_open(model) && !on_overlay(&at) {
                model.mode = Mode::Work;
                if button == MouseButton::Left {
                    return;
                }
            }
            if button == MouseButton::Right
                && let Some(target) = menu_target(model, &at, &mouse)
            {
                clear_error(model);
                model.selection = None;
                let at = (mouse.column, mouse.row);
                model.mode = Mode::Menu(menu::open(model, target, at));
                return;
            }
            // Only the left button presses the frontend's own things, and
            // another leaves a drag to finish.
            if button != MouseButton::Left {
                match model.grip.clone() {
                    Some(Grip::Process(path, _)) => {
                        report(model, &path, &mouse, fx);
                        return;
                    }
                    Some(Grip::Selecting | Grip::Line(..) | Grip::Float(..)) => return,
                    None if !matches!(at, Spot::Pane(_)) => return,
                    None => {}
                }
            }
            clear_error(model);
            model.selection = None;
            click(model, at, &mouse, fx);
        }
        MouseEventKind::Drag(button) | MouseEventKind::Up(button) => {
            let released = matches!(mouse.kind, MouseEventKind::Up(_));
            // Only the button that began a grip ends it; another's go to a
            // process that holds the mouse, and leave a selection be.
            let began = match model.grip.clone() {
                Some(Grip::Process(path, began)) => {
                    report(model, &path, &mouse, fx);
                    began
                }
                Some(Grip::Selecting) if button == MouseButton::Left => {
                    drag_selection(model, &mouse, released, fx);
                    MouseButton::Left
                }
                Some(grip @ (Grip::Line(..) | Grip::Float(..))) if button == MouseButton::Left => {
                    if !released {
                        drag_grip(model, grip, &mouse, fx);
                    }
                    MouseButton::Left
                }
                Some(Grip::Selecting | Grip::Line(..) | Grip::Float(..)) | None => return,
            };
            if released && button == began {
                model.grip = None;
            }
        }
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
            if let Mode::Help { scroll } = model.mode =>
        {
            let notch = u16::try_from(NOTCH).unwrap_or(u16::MAX);
            let scroll = if mouse.kind == MouseEventKind::ScrollUp {
                scroll.saturating_sub(notch)
            } else {
                scroll.saturating_add(notch).min(chrome::help_last(model))
            };
            model.mode = Mode::Help { scroll };
        }
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if model.palette().is_some() => {
            if let Mode::Palette(open) = std::mem::replace(&mut model.mode, Mode::Work) {
                let down = mouse.kind == MouseEventKind::ScrollDown;
                model.mode = Mode::Palette(palette::scrolled(model, open, down, NOTCH));
            }
        }
        MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if !waiting => {
            wheel(model, &mouse, fx);
        }
        _ => {}
    }
}

/// A press at `at`: of the left button anywhere, or of another on a pane,
/// where only the left selects. While a line or a confirmation waits, only
/// the foot answers; while a form is open, the foot and the form do, and a
/// press anywhere else cancels it.
fn click(model: &mut Model, at: Spot, mouse: &MouseEvent, fx: &mut Vec<Effect>) {
    let waiting = matches!(model.mode, Mode::Line(..) | Mode::Confirm(_));
    match at {
        Spot::Foot(press) => pressed(model, press, fx),
        Spot::Form(at) => form_click(model, at),
        Spot::Palette(entry) => {
            if let Mode::Palette(open) = std::mem::replace(&mut model.mode, Mode::Work) {
                let picked = palette::pick(open, entry);
                let outcome = palette::enter(model, picked);
                palette_done(model, outcome, fx);
            }
        }
        Spot::PaletteBox | Spot::HelpBox | Spot::MenuBox => {}
        Spot::Menu(does) => {
            if let Mode::Menu(open) = std::mem::replace(&mut model.mode, Mode::Work) {
                let outcome = menu::run(model, open, Some(does));
                menu_done(model, outcome, fx);
            }
        }
        Spot::Guide(c) => {
            model.mode = Mode::Work;
            action(model, c, fx);
        }
        _ if matches!(model.mode, Mode::Form(_)) => model.mode = Mode::Work,
        _ if waiting => {}
        Spot::Card(c) => {
            model.mode = Mode::Work;
            action(model, c, fx);
        }
        Spot::Tab(tab) => {
            model.mode = Mode::Work;
            if model.shown.as_ref() != Some(&tab) {
                model.showing = None;
            }
            model.shown = Some(tab);
        }
        Spot::Fold(row) => toggle_fold(model, row),
        Spot::Summary => {
            model.mode = Mode::Work;
            jump(model, fx);
        }
        Spot::Row(row) => {
            model.mode = Mode::Work;
            if let Some(selected) = model.rows().iter().position(|p| *p == row) {
                model.panel.selected = selected;
            }
            choose_row(model, row, fx);
        }
        Spot::Pane(path) => {
            if let Some(tab) = model.shown.clone() {
                model.focus.insert(tab, path.clone());
            }
            if sizing(model) {
                return;
            }
            model.mode = Mode::Work;
            let MouseEventKind::Down(button) = mouse.kind else {
                return;
            };
            model.grip = if report(model, &path, mouse, fx) {
                Some(Grip::Process(path, button))
            } else if button == MouseButton::Left
                && let Some(cell) = cell_at(model, &path, mouse)
            {
                model.selection = Some(Selection {
                    path,
                    from: cell,
                    to: cell,
                });
                Some(Grip::Selecting)
            } else {
                None
            };
        }
        Spot::Border(path) => {
            if let Some(tab) = model.shown.clone() {
                model.focus.insert(tab, path.clone());
            }
            if !sizing(model) {
                model.mode = Mode::Work;
            }
            let sides = sides_at(model, &path, mouse);
            model.grip = model.laid().map(|laid| Grip::Float(path, sides, laid));
        }
        Spot::Line(edge) => {
            if !sizing(model) {
                model.mode = Mode::Work;
            }
            model.grip = model.laid().map(|laid| Grip::Line(edge, laid));
        }
        Spot::Nothing | Spot::PanelSpace => {
            if matches!(model.mode, Mode::Prefix | Mode::InPanel) {
                model.mode = Mode::Work;
            }
        }
    }
}

/// A press in the form's box: on an agent found, it is picked; on a field's
/// row, the keys go to that field; on a folder listed, it is picked.
fn form_click(model: &mut Model, at: FormSpot) {
    let Mode::Form(mut open) = std::mem::replace(&mut model.mode, Mode::Work) else {
        return;
    };
    open.error = None;
    match at {
        FormSpot::Agent(agent) => {
            open.at = FormField::Agent;
            if model.agent_found(agent) {
                open.agent = agent;
            }
        }
        FormSpot::Field(field) => open.at = field,
        FormSpot::Choice(at) => {
            open.at = FormField::Folder;
            let choices = form::folder_choices(model, &open);
            open.picked = choices.into_iter().nth(at).map(|c| c.path);
        }
        FormSpot::Inside => {}
    }
    model.mode = Mode::Form(form::settle(model, open));
}

/// Whether the mode arranges or sizes the tab shown, so a press on a pane
/// only focuses it.
fn sizing(model: &Model) -> bool {
    matches!(model.mode, Mode::Arrange | Mode::Resize)
}

/// The sides of the border of the float at `path` the mouse is on: one, or
/// two at a corner.
fn sides_at(model: &Model, path: &Path, mouse: &MouseEvent) -> Sides {
    let Some(inside) = model.layout().and_then(|l| area_of(&l, path)) else {
        return Sides::default();
    };
    Sides {
        top: mouse.row + 1 == inside.row,
        bottom: mouse.row == inside.row + inside.rows.get(),
        left: mouse.column + 1 == inside.col,
        right: mouse.column == inside.col + inside.cols.get(),
    }
}

/// A drag of a line or a float's border: it follows the mouse, and the tab's
/// arrangement is asked of the mux as each change is made. Once the tab is
/// laid out other than as the grip holds it, the grip lets go.
fn drag_grip(model: &mut Model, grip: Grip, mouse: &MouseEvent, fx: &mut Vec<Effect>) {
    let (Some(tab), Some(now)) = (model.shown.clone(), model.laid()) else {
        model.grip = None;
        return;
    };
    let held = match &grip {
        Grip::Line(_, laid) | Grip::Float(_, _, laid) => laid,
        Grip::Process(..) | Grip::Selecting => return,
    };
    if *held != now {
        model.grip = None;
        return;
    }
    let from = current(model, &tab);
    let area = model.area();
    let to = match &grip {
        Grip::Line(edge, _) => {
            let at = if edge.across { mouse.column } else { mouse.row };
            drag(&from, edge, at, area)
        }
        Grip::Float(path, sides, _) => stretch(&from, path, *sides, mouse.row, mouse.column, area),
        Grip::Process(..) | Grip::Selecting => return,
    };
    if to == from {
        return;
    }
    arrange(model, &tab, Some(to), fx);
    // The grip holds the tab as its own drag lays it out.
    model.grip = match (grip, model.laid()) {
        (Grip::Line(edge, _), Some(laid)) => Some(Grip::Line(edge, laid)),
        (Grip::Float(path, sides, _), Some(laid)) => Some(Grip::Float(path, sides, laid)),
        _ => None,
    };
}

/// A foot item pressed.
fn pressed(model: &mut Model, press: Press, fx: &mut Vec<Effect>) {
    match press {
        Press::Menu => open_menu(model),
        Press::Action(c) => {
            model.mode = Mode::Work;
            action(model, c, fx);
        }
        Press::Key(code) => on_key(model, KeyEvent::new(code, KeyModifiers::NONE), fx),
        Press::Nothing => {}
    }
}

/// The cell of the screen of the pane at `path` nearest the mouse, which may
/// be smaller than its area.
fn cell_at(model: &Model, path: &Path, mouse: &MouseEvent) -> Option<(u16, u16)> {
    let area = area_of(&model.layout()?, path)?;
    let pane = model.screens.get(path)?;
    let top = screen_top(pane);
    let col = mouse.column.clamp(area.col, area.col + area.cols.get() - 1);
    let last = area.row + area.rows.get() - 1;
    let row = mouse.row.clamp(area.row, last);
    let (rows, cols) = pane.parser.screen().size();
    let row = (row - area.row).saturating_sub(top).min(rows.get() - 1);
    Some((row, (col - area.col).min(cols.get() - 1)))
}

/// Whether the process at `path` is running and asked for reports of the
/// mouse of this kind.
fn asks(model: &Model, path: &Path, mouse: &MouseEvent) -> bool {
    model.screens.get(path).is_some_and(|pane| {
        let live = matches!(pane.state, PaneState::Live | PaneState::Stale);
        live && asks_for(pane.parser.screen().mouse_protocol_mode(), mouse.kind)
    })
}

/// Reports the mouse to the process at `path`, if it is running and asked for
/// such reports; whether it asked for reports of this kind.
fn report(model: &Model, path: &Path, mouse: &MouseEvent, fx: &mut Vec<Effect>) -> bool {
    if !asks(model, path, mouse) {
        return false;
    }
    let Some(pane) = model.screens.get(path) else {
        return false;
    };
    let screen = pane.parser.screen();
    let mode = screen.mouse_protocol_mode();
    let bytes = cell_at(model, path, mouse)
        .and_then(|cell| encode_mouse(mouse, cell, mode, screen.mouse_protocol_encoding()));
    if let Some(bytes) = bytes {
        fx.push(Effect::Call(Op::Send {
            path: path.clone(),
            bytes,
        }));
    }
    true
}

/// A drag of the selection; a release copies what it holds, and a press that
/// never left its cell selects nothing.
fn drag_selection(model: &mut Model, mouse: &MouseEvent, released: bool, fx: &mut Vec<Effect>) {
    let Some(mut selection) = model.selection.take() else {
        return;
    };
    if let Some(cell) = cell_at(model, &selection.path, mouse) {
        selection.to = cell;
    }
    if released {
        if selection.from == selection.to {
            return;
        }
        if let Some(pane) = model.screens.get(&selection.path) {
            let ((first_row, first_col), (last_row, last_col)) = selection.ordered();
            let text =
                pane.parser
                    .screen()
                    .contents_between(first_row, first_col, last_row, last_col + 1);
            if !text.trim().is_empty() {
                fx.push(Effect::Copy(text));
            }
        }
    }
    model.selection = Some(selection);
}

/// The wheel over a pane: reported to a process that asked for the wheel, which
/// the oldest mode cannot carry; on a full-screen
/// program, which has no history here, the arrows; or else the pane's history.
fn wheel(model: &mut Model, mouse: &MouseEvent, fx: &mut Vec<Effect>) {
    let Spot::Pane(path) = spot(model, mouse.column, mouse.row) else {
        return;
    };
    if report(model, &path, mouse, fx) {
        return;
    }
    let Some(pane) = model.screens.get_mut(&path) else {
        return;
    };
    let up = mouse.kind == MouseEventKind::ScrollUp;
    let live = matches!(pane.state, PaneState::Live | PaneState::Stale);
    if live && pane.parser.screen().alternate_screen() {
        let code = if up { KeyCode::Up } else { KeyCode::Down };
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        let bytes = encode_key(&key, Modes::from(pane.parser.screen())).unwrap_or_default();
        fx.push(Effect::Call(Op::Send {
            path,
            bytes: bytes.repeat(NOTCH),
        }));
        return;
    }
    let at = pane.parser.screen().scrollback();
    let to = if up {
        at.saturating_add(NOTCH)
    } else {
        at.saturating_sub(NOTCH)
    };
    pane.parser.screen_mut().set_scrollback(to);
    model.selection = None;
}

/// A key in the panel. Every key but those that leave it stays in it.
fn in_panel(model: &mut Model, key: &KeyEvent, fx: &mut Vec<Effect>) {
    model.mode = Mode::InPanel;
    let rows = model.rows();
    let n = rows.len().max(1);
    match (key.code, rows.into_iter().nth(model.panel.selected)) {
        (KeyCode::Up, _) => model.panel.selected = (model.panel.selected + n - 1) % n,
        (KeyCode::Down, _) => model.panel.selected = (model.panel.selected + 1) % n,
        (KeyCode::Esc, _) => model.mode = Mode::Work,
        (KeyCode::Char(' '), Some(row)) => toggle_fold(model, row),
        (KeyCode::Left, Some(row))
            if !model.children(&row).is_empty() && !model.panel.folded.contains(&row) =>
        {
            toggle_fold(model, row);
        }
        (KeyCode::Right, Some(row)) => {
            if model.panel.folded.contains(&row) {
                toggle_fold(model, row);
            } else {
                model.mode = Mode::Work;
            }
        }
        (KeyCode::Enter, Some(row)) => choose_row(model, row, fx),
        (KeyCode::Char('l'), Some(row)) if !row.is_root() => ask_rename(model, row),
        (KeyCode::Char('e'), Some(row)) if !row.is_root() => confirm_end(model, &row),
        _ => {}
    }
}

/// A row chosen: its home tab shows, opened if the view lacks it, with
/// the session the row is or is in seated; the row's process, if the tab draws
/// it, comes back if hidden and takes focus. Leaves the panel.
fn choose_row(model: &mut Model, row: Path, fx: &mut Vec<Effect>) {
    model.mode = Mode::Work;
    let tab = model.home(&row);
    if let Some(session) = model.session_holding(&tab, &row) {
        model.seats.insert(tab.clone(), session);
    }
    show(model, tab.clone(), fx);
    if !model.draws(&tab).paths().contains(&row) {
        return;
    }
    if model.shown.as_ref() == Some(&tab)
        && model.hidden().contains(&&row)
        && let Some(placed) = model.placed(&row)
    {
        arrange(model, &tab, Some(placed), fx);
    }
    model.focus.insert(tab, row);
}

/// Shows `tab`, or opens it and shows it once a watched view holds it.
fn show(model: &mut Model, tab: Path, fx: &mut Vec<Effect>) {
    if model.view.holds(&tab) {
        model.showing = None;
        model.shown = Some(tab);
    } else {
        model.showing = Some(tab.clone());
        fx.push(Effect::Call(Op::Open(tab)));
    }
}

/// What a make or start answered made that opens or shows a tab.
enum Made {
    Project,
    Session,
}

/// A key in arrange mode. Every key but `Esc` stays in it, and those it does
/// not bind are dropped.
fn in_arrange(model: &mut Model, key: &KeyEvent, fx: &mut Vec<Effect>) {
    model.mode = Mode::Arrange;
    if key.modifiers != KeyModifiers::NONE {
        return;
    }
    let shown = model.shown.clone();
    let focus = model.focus().cloned();
    match (key.code, shown, focus) {
        (KeyCode::Esc, _, _) => model.mode = Mode::Work,
        (KeyCode::Char('r'), Some(_), _) => model.mode = Mode::Resize,
        (KeyCode::Char('d'), Some(tab), _) => arrange(model, &tab, None, fx),
        (KeyCode::Char('h'), Some(tab), Some(focus)) => hide_pane(model, &tab, &focus, fx),
        (KeyCode::Char('f'), Some(tab), Some(focus)) => float_or_tile(model, &tab, &focus, fx),
        (code, Some(tab), Some(focus)) => {
            if let Some(direction) = direction(code) {
                let from = current(model, &tab);
                let moved = if floats(&from, &focus) {
                    nudge(&from, &focus, direction, model.area())
                } else {
                    move_pane(&from, &focus, direction)
                };
                if moved != from {
                    arrange(model, &tab, Some(moved), fx);
                }
            }
        }
        _ => {}
    }
}

/// Hides `pane` in `tab`.
fn hide_pane(model: &mut Model, tab: &Path, pane: &Path, fx: &mut Vec<Effect>) {
    let hidden = hide(&current(model, tab), pane);
    arrange(model, tab, Some(hidden), fx);
}

/// Floats `pane` in `tab`, or tiles it again if it floats.
fn float_or_tile(model: &mut Model, tab: &Path, pane: &Path, fx: &mut Vec<Effect>) {
    let from = current(model, tab);
    let changed = if floats(&from, pane) {
        tile(&from, pane)
    } else {
        float(&from, pane, model.area())
    };
    arrange(model, tab, Some(changed), fx);
}

/// A key in resize mode: the arrows size the process in focus, Enter and Esc
/// leave, and every other key is dropped.
fn in_resize(model: &mut Model, key: &KeyEvent, fx: &mut Vec<Effect>) {
    model.mode = Mode::Resize;
    if key.modifiers != KeyModifiers::NONE {
        return;
    }
    if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
        model.mode = Mode::Work;
        return;
    }
    let (Some(direction), Some(tab), Some(focus)) = (
        direction(key.code),
        model.shown.clone(),
        model.focus().cloned(),
    ) else {
        return;
    };
    let from = current(model, &tab);
    let sized = resize(&from, &focus, direction, model.area());
    if sized != from {
        arrange(model, &tab, Some(sized), fx);
    }
}

/// Whether `arrangement` floats `pane`.
fn floats(arrangement: &Arrangement, pane: &Path) -> bool {
    arrangement.floating.iter().any(|f| f.path == *pane)
}

fn direction(code: KeyCode) -> Option<Direction> {
    match code {
        KeyCode::Up => Some(Direction::Up),
        KeyCode::Down => Some(Direction::Down),
        KeyCode::Left => Some(Direction::Left),
        KeyCode::Right => Some(Direction::Right),
        _ => None,
    }
}

/// What a change to `tab` starts from: its arrangement for the processes now,
/// or on a default tab what the default draws.
fn current(model: &Model, tab: &Path) -> Arrangement {
    model.current(tab)
}

/// Asks that `tab` be arranged so, and draws it so meanwhile; moves faster
/// than the watch build on it. The mux sends no view for a change of nothing,
/// so none is asked. A view seen before this call cannot have overtaken it.
fn arrange(model: &mut Model, tab: &Path, arrangement: Option<Arrangement>, fx: &mut Vec<Effect>) {
    if model.seated(tab) == arrangement {
        return;
    }
    model.overtaken.remove(tab);
    *model.unanswered.entry(tab.clone()).or_default() += 1;
    let asked = model.arranging.entry(tab.clone()).or_default();
    asked.push(arrangement.clone());
    fx.push(Effect::Call(Op::Arrange(tab.clone(), arrangement)));
}

fn toggle_fold(model: &mut Model, row: Path) {
    if !model.panel.folded.remove(&row) {
        model.panel.folded.insert(row);
    }
}

/// Asks to end `path` and every node below it: the list starts with `path`.
fn confirm_end(model: &mut Model, path: &Path) {
    let mut list: Vec<Path> = model
        .tree
        .processes
        .keys()
        .chain(model.tree.projects.keys())
        .filter(|p| p.is_at_or_below(path))
        .cloned()
        .collect();
    list.sort();
    model.mode = Mode::Confirm(list);
}

/// Asks for a new label of `path`, the line starting with its label.
fn ask_rename(model: &mut Model, path: Path) {
    let label = model.label_of(&path).to_string();
    model.mode = Mode::Line(Field::Rename(path), label);
}

/// An action: the letter of a menu item, pressed or clicked. Any letter it
/// does not bind cancels; a command that would do nothing does nothing but
/// say why, as [`chrome::why_not`] does.
fn action(model: &mut Model, c: char, fx: &mut Vec<Effect>) {
    // A command that would do nothing says why, however it was asked for.
    if let Some(why) = chrome::command_of(c).and_then(|command| chrome::why_not(model, command)) {
        model.error = Some(why.to_string());
        return;
    }
    let shown = model.shown.clone();
    let focus = model.focus().cloned();
    match (c, shown, focus) {
        ('w', _, _) => model.mode = Mode::Form(form::project_form(model)),
        ('a', shown, _) => match shown.and_then(|tab| model.project_of(&tab)) {
            Some(project) => model.mode = Mode::Form(form::session_form(model, project)),
            None => {
                model.error = Some("a session goes in a project: show its tab, or make one".into());
            }
        },
        (' ', _, _) => model.mode = Mode::Palette(palette::open(model, PaletteKind::GoTo)),
        (':', _, _) => model.mode = Mode::Palette(palette::open(model, PaletteKind::Commands)),
        ('?', _, _) => model.mode = Mode::Help { scroll: 0 },
        ('p', _, _) => enter_panel(model),
        ('f', _, _) => model.panel.shown = !model.panel.shown,
        ('c', Some(tab), _) => fx.push(Effect::Call(Op::Close(tab))),
        ('t', Some(tab), _) => {
            let tabs = model.tabs();
            let at = tabs.iter().position(|t| **t == tab).map_or(0, |i| i + 1);
            let next = tabs.get(at % tabs.len().max(1)).map(|t| (*t).clone());
            if next.as_ref() != Some(&tab) {
                model.showing = None;
            }
            model.shown = next;
        }
        ('m', Some(tab), _) => {
            model.zoomed.remove(&tab);
            model.mode = Mode::Arrange;
        }
        ('z', Some(tab), Some(focus)) => {
            if model.zoom_of(&tab) == Some(&focus) {
                model.zoomed.remove(&tab);
            } else {
                model.zoomed.insert(tab, focus);
            }
        }
        ('n', Some(tab), Some(focus)) => {
            let drawn = drawn(model);
            let at = drawn.iter().position(|p| *p == focus).map_or(0, |i| i + 1);
            if let Some(next) = drawn.get(at % drawn.len().max(1)) {
                model.focus.insert(tab, next.clone());
            }
        }
        ('s', Some(tab), focus) => {
            let seat = model.seat_of(&tab);
            let workspace = match (seat, focus) {
                (Some(seat), Some(focus)) if focus.is_at_or_below(&seat) => seat,
                _ => tab,
            };
            model.mode = Mode::Line(Field::Process(workspace), String::new());
        }
        ('r', _, Some(focus)) => {
            let stopped = model
                .screens
                .get(&focus)
                .is_some_and(|p| matches!(p.state, PaneState::Exited(_) | PaneState::Saved));
            if stopped && let Some(area) = model.layout().and_then(|l| area_of(&l, &focus)) {
                let size = size_of(&area);
                fx.push(Effect::Call(Op::Run { path: focus, size }));
            }
        }
        ('l', _, Some(focus)) => ask_rename(model, focus),
        ('l', Some(tab), None) if !tab.is_root() => ask_rename(model, tab),
        ('e', _, Some(focus)) => confirm_end(model, &focus),
        ('j', _, _) => jump(model, fx),
        ('i', _, _) => {
            model.mode = Mode::Inbox { selected: 0 };
            // An item's age, and a send's time, need the time.
            fx.push(Effect::Wake(0));
        }
        ('q', _, _) => fx.push(Effect::Exit(None)),
        _ => {}
    }
}

/// The panel's row of the tab shown, or the first.
fn shown_row(model: &Model) -> usize {
    model
        .rows()
        .iter()
        .position(|p| Some(p) == model.shown.as_ref())
        .unwrap_or(0)
}

/// The processes the tab shown draws when it zooms none, in label order.
fn drawn(model: &Model) -> Vec<Path> {
    let drawn = model.layout_with(None).map(|l| l.drawn).unwrap_or_default();
    model
        .ordered(drawn.into_iter().map(|(p, _)| p))
        .paths()
        .to_vec()
}

/// The area `layout` draws `path` in, if it draws it.
fn area_of(layout: &Layout, path: &Path) -> Option<Area> {
    layout
        .drawn
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, a)| *a)
}

/// The label typed, or why it is not one.
fn label_typed(model: &mut Model, text: &str) -> Option<Label> {
    let label = Label::parse(text).ok();
    if label.is_none() {
        model.error = Some(format!(
            "{text:?} is not a name: 1 to 64 characters, none of them control or unseen"
        ));
    }
    label
}

/// The line typed is done.
fn line_done(model: &mut Model, field: Field, text: &str, fx: &mut Vec<Effect>) {
    match field {
        Field::Process(tab) => start_line(model, &tab, text, fx),
        Field::SendTo { selected } => send_to_match(model, selected, text, fx),
        Field::Rename(path) => {
            if let Some(label) = label_typed(model, text)
                && label.as_str() != model.label_of(&path)
            {
                fx.push(Effect::Call(Op::Rename { path, label }));
            }
        }
    }
}

/// A key in the form: it stays open, is cancelled, or makes what it says.
fn in_form(model: &mut Model, open: form::Form, key: &KeyEvent, fx: &mut Vec<Effect>) {
    match form::key(model, open, key) {
        Outcome::Open(open) => model.mode = Mode::Form(open),
        Outcome::Cancelled => {}
        Outcome::Make { label, folder } => {
            model.claimed.push(Claim {
                parent: Path::root(),
                label: label.clone(),
                answered: false,
            });
            fx.push(Effect::Call(Op::Make { label, folder }));
        }
        Outcome::Start {
            project,
            label,
            folder,
            agent,
        } => {
            model.agent = agent;
            model.claimed.push(Claim {
                parent: project.clone(),
                label: label.clone(),
                answered: false,
            });
            // Laid out as the seat, by its label, as it will be once started.
            let new = stand_in(model, &project);
            let size = model
                .layout_seating(&new, label.as_str())
                .and_then(|l| area_of(&l, &new))
                .and_then(|a| size_of(&a));
            fx.push(Effect::Call(Op::Start {
                parent: project,
                label,
                command: session_command(agent),
                kind: Kind::Session,
                folder: Some(folder),
                size,
            }));
        }
    }
}

/// A path no node under `parent` has, to lay out what is not started yet:
/// a control character starts it, which a line typed cannot hold.
fn stand_in(model: &Model, parent: &Path) -> Path {
    (0u32..)
        .filter_map(|n| Segment::new(format!("\u{1}{n}")).ok())
        .map(|segment| parent.child(segment))
        .find(|path| !model.tree.holds(path))
        .unwrap_or_else(|| parent.clone())
}

/// A start from the typed line: its first word is the process's label, the
/// rest its command.
fn start_line(model: &mut Model, workspace: &Path, text: &str, fx: &mut Vec<Effect>) {
    let words = match shell_words::split(text) {
        Ok(words) => words,
        Err(why) => {
            model.error = Some(format!("cannot read that line: {why}"));
            return;
        }
    };
    let parts = words
        .split_first()
        .and_then(|(name, argv)| Some((name, argv.split_first()?)));
    let Some((name, (program, args))) = parts else {
        model.error = Some("a start needs a name, then a command".into());
        return;
    };
    let Some(label) = label_typed(model, name) else {
        return;
    };
    // Laid out by its label, as it will be once started.
    let new = stand_in(model, workspace);
    let size = model
        .layout_with(Some((&new, label.as_str())))
        .and_then(|l| area_of(&l, &new))
        .and_then(|a| size_of(&a));
    let command = args
        .iter()
        .fold(Command::new(program.as_str()), |c, arg| c.arg(arg.as_str()));
    fx.push(Effect::Call(Op::Start {
        parent: workspace.clone(),
        label,
        command,
        kind: Kind::Plain,
        folder: None,
        size,
    }));
}

fn on_paste(model: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    match &mut model.mode {
        Mode::Work => send(model, |m| Some(encode_paste(text, m)), fx),
        Mode::Form(_) => {
            if let Mode::Form(open) = std::mem::replace(&mut model.mode, Mode::Work) {
                model.mode = Mode::Form(form::paste(model, open, text));
            }
        }
        Mode::Palette(_) => {
            if let Mode::Palette(open) = std::mem::replace(&mut model.mode, Mode::Work) {
                model.mode = Mode::Palette(palette::paste(model, open, text));
            }
        }
        Mode::Line(_, line) => line.extend(text.chars().filter(|c| !c.is_control())),
        _ => {}
    }
}

fn on_output(model: &mut Model, path: &Path, output: Output) {
    let Some(pane) = model.screens.get_mut(path) else {
        return;
    };
    match output {
        Output::Screen(size, bytes) => {
            let state = match pane.state {
                PaneState::Stale => PaneState::Live,
                other => other,
            };
            *pane = Pane::new(size, state);
            pane.parser.process(&bytes);
            model.retries.remove(&Held::Attach(path.clone()));
            model.asked.remove(path);
        }
        Output::Bytes(bytes) => pane.parser.process(&bytes),
        Output::Resized(size) => {
            pane.parser.screen_mut().set_size(size.rows(), size.cols());
            model.asked.remove(path);
        }
        Output::Exited(code) => pane.state = PaneState::Exited(code),
    }
}

/// Whether the tree going from `old` to `new` runs a process again at a path
/// that had exited or was saved.
fn runs_again(old: Option<&Process>, new: &Process) -> bool {
    new.status == Status::Running
        && old.is_some_and(|o| matches!(o.status, Status::Exited(_) | Status::Saved))
}

/// What was pending, if the tree now shows it: its row flashes, and a
/// project the user made with the form offers the form of a session in it,
/// unless the user went on to another mode.
fn arrive(model: &mut Model) {
    if let Some(path) = model.pending.take_if(|p| model.tree.holds(p)) {
        flash(model, &path);
        if model.offering.take_if(|o| *o == path).is_some()
            && model.mode == Mode::Work
            && model.is_project(&path)
        {
            model.mode = Mode::Form(form::session_form(model, path.clone()));
        }
        model.arrived = Some(path);
    }
}

fn on_watched(model: &mut Model, event: Event, fx: &mut Vec<Effect>) {
    match event {
        Event::Changed(process) => {
            let label = process.label.as_str().to_string();
            model.labels.insert(process.path.clone(), label);
            if process.kind == Kind::Session {
                model.sessions_seen.insert(process.path.clone());
            }
            if let Some(incoming) = &mut model.incoming {
                incoming.processes.insert(process.path.clone(), process);
            } else {
                if runs_again(model.tree.processes.get(&process.path), &process) {
                    model.restarted.insert(process.path.clone());
                }
                model.tree.processes.insert(process.path.clone(), process);
                arrive(model);
            }
        }
        Event::Project(project) => {
            let label = project.label.as_str().to_string();
            model.labels.insert(project.path.clone(), label);
            let tree = model.incoming.as_mut().unwrap_or(&mut model.tree);
            tree.projects.insert(project.path.clone(), project);
            arrive(model);
        }
        Event::Ended(path) => {
            let tree = model.incoming.as_mut().unwrap_or(&mut model.tree);
            tree.processes.remove(&path);
            tree.projects.remove(&path);
            model.panel.folded.remove(&path);
            // Only an end closes a tab: a path merely missing from the tree
            // may be saved and not read yet, or a holder not read.
            if model.incoming.is_none() && model.view.holds(&path) {
                fx.push(Effect::Call(Op::Close(path)));
            }
        }
        Event::Live => {
            if let Some(tree) = model.incoming.take() {
                for (path, process) in &tree.processes {
                    if runs_again(model.tree.processes.get(path), process) {
                        model.restarted.insert(path.clone());
                    }
                }
                model.tree = tree;
                // A make or start answered that this tree does not show
                // went before it was read: only one under way claims still.
                model.claimed.retain(|c| !c.answered);
                arrive(model);
            }
            model.retries.remove(&Held::Tree);
            reached(model, "workspaces");
        }
    }
}

/// Takes `view`, the view watch's alone; a tab this frontend opened shows once
/// `view` holds it; a shown tab no longer in it gives way to the next tab, the
/// first after the last, or none when the view is empty.
fn adopt(model: &mut Model, view: View) {
    let tabs = view.paths();
    if let Some(tab) = model.showing.take_if(|t| tabs.contains(&&*t)) {
        model.shown = Some(tab);
    }
    model
        .giving_way
        .retain(|tab, failed| !*failed && tabs.contains(&tab));
    model.root_asked = false;
    let kept = model.shown.as_ref().is_some_and(|s| tabs.contains(&s));
    if !kept {
        let at = model
            .shown
            .as_ref()
            .and_then(|s| model.view.paths().iter().position(|t| *t == s))
            .unwrap_or(0);
        model.shown = tabs.get(at).or(tabs.first()).copied().cloned();
    }
    model.view = view;
}

/// A call of `arrange` of `tab` answered. The watch can skip a value, since a
/// watcher that falls behind has its stream ended and the one made again sends
/// only the view then, so with none left unanswered the next view of
/// another's stands. If the last call was not stored, or another's view came
/// while it was out and may be the last there is, the view is what is true
/// now.
fn arrange_answered(model: &mut Model, tab: &Path, stored: bool) {
    let left = model.unanswered.remove(tab).unwrap_or(1).saturating_sub(1);
    if left > 0 {
        model.unanswered.insert(tab.clone(), left);
    } else if model.overtaken.remove(tab) || !stored {
        model.arranging.remove(tab);
    }
}

fn on_answer(model: &mut Model, op: Op, reply: Reply, fx: &mut Vec<Effect>) {
    // A make or start refused or failed claims its label no more; one
    // answered claims it until the tree shows it.
    let claim = match &op {
        Op::Start { parent, label, .. } => Some((parent.clone(), label)),
        Op::Make { label, .. } => Some((Path::root(), label)),
        _ => None,
    };
    if let Some((parent, label)) = claim
        && let Some(at) = (model.claimed.iter())
            .position(|c| c.parent == parent && c.label == *label && !c.answered)
    {
        if matches!(reply, Reply::Value(_)) {
            model.claimed[at].answered = true;
        } else {
            model.claimed.remove(at);
        }
    }
    if let Op::LatestReport(path) = &op {
        report_answered(model, path, &reply);
        return;
    }
    // An open refused or failed shows nothing later.
    if let Op::Open(tab) = &op
        && !matches!(reply, Reply::Value(_))
        && model.showing.as_ref() == Some(tab)
    {
        model.showing = None;
    }
    if let Op::Arrange(tab, _) = &op {
        arrange_answered(model, tab, matches!(reply, Reply::Value(_)));
    }
    let gone = |name: &str| name == mux::Refused::NoTab.name();
    if let (Op::Close(tab), Reply::Failed(_)) | (Op::Close(tab), Reply::Refused(_)) = (&op, &reply)
        && !matches!(&reply, Reply::Refused(name) if gone(name))
        && let Some(failed) = model.giving_way.get_mut(tab)
    {
        *failed = true;
    }
    if let Op::Publish { topic, value, then } = &op {
        // The chain ends at its last answer or at a failure, freeing its item.
        if (!matches!(reply, Reply::Value(_)) || then.is_empty())
            && let Some(id) = item_of(topic)
        {
            model.sorting.remove(&id);
        }
        match &reply {
            Reply::Value(_) => published(model, topic, value, then.clone(), fx),
            Reply::Mismatched => {
                let said = said(model, &op);
                model.error = Some(format!("{said} failed: the hub is of another build"));
            }
            Reply::Refused(name) => {
                model.error = Some(format!("{} was refused: {name}", said(model, &op)));
            }
            Reply::Failed(why) => model.error = Some(format!("{} failed: {why}", said(model, &op))),
        }
        return;
    }
    match reply {
        Reply::Value(value) => {
            // What was made or started is pending at the path its answer
            // gave until the tree shows it; a project's tab opens once it is
            // there, and a session is seated in its project's, which shows.
            // None: the call made nothing.
            let made = match &op {
                Op::Start { kind, .. } => {
                    Some(serde_json::from_value::<Process>(value.clone()).map(|p| {
                        let text = started_text(model, &p);
                        (
                            p.path,
                            (*kind == Kind::Session).then_some(Made::Session),
                            text,
                        )
                    }))
                }
                Op::Make { .. } => {
                    Some(serde_json::from_value::<Project>(value.clone()).map(|p| {
                        let folder = model.tilde(&p.folder);
                        let text = format!("made {} \u{b7} {folder}", p.label);
                        (p.path, Some(Made::Project), text)
                    }))
                }
                _ => None,
            };
            match &op {
                Op::End(path) => toast(model, format!("ended {}", model.label_of(path)), None),
                Op::Rename { label, .. } => toast(model, format!("renamed to {label}"), None),
                _ => {}
            }
            match made {
                Some(Ok((path, made, text))) => {
                    toast(model, text, None);
                    match made {
                        Some(Made::Project) => show(model, path.clone(), fx),
                        Some(Made::Session) => {
                            let tab = path.parent();
                            model.seats.insert(tab.clone(), path.clone());
                            show(model, tab, fx);
                        }
                        None => {}
                    }
                    model.offering = matches!(made, Some(Made::Project)).then(|| path.clone());
                    model.pending = Some(path);
                    arrive(model);
                }
                Some(Err(why)) => {
                    let said = said(model, &op);
                    model.error = Some(format!("{said} answered what is not one: {why}"));
                }
                None => {}
            }
            // The view comes only from its watch, whose views are in order;
            // an answer may be older than the one watched last, so it moves
            // no frontend: the tab `showing` waits for shows once a watched
            // view holds it.
            if let Op::Open(tab) = op
                && let Err(why) = serde_json::from_value::<View>(value)
            {
                let tab = model.label_of(&tab);
                model.error = Some(format!("open {tab} answered what is not a view: {why}"));
            }
        }
        Reply::Refused(name) => match (workspaces_refusal(&name), &op) {
            (
                Some(Refused::Unknown),
                Op::Attach(path) | Op::Send { path, .. } | Op::Resize { path, .. },
            ) => {
                // Nothing there, or a start, run or cleanup has claimed it:
                // the tree says which, by an end or a change, so it stays.
                let path = path.clone();
                model.asked.remove(&path);
                if matches!(op, Op::Attach(_)) {
                    lose(model, Held::Attach(path), None, fx);
                }
            }
            (Some(Refused::Unknown), Op::Run { path, .. } | Op::End(path)) => {
                let gone = |p: &Path| !(p == path || matches!(op, Op::End(_)) && p.is_below(path));
                model.tree.retain(gone);
                if let Some(incoming) = &mut model.incoming {
                    incoming.retain(gone);
                }
            }
            (Some(Refused::NotRunning), Op::Attach(path)) => {
                if let Some(pane) = model.screens.get_mut(path) {
                    pane.state = PaneState::Saved;
                }
            }
            // Another frontend closed the gone path's tab first.
            (_, Op::Close(_)) if name == mux::Refused::NoTab.name() => {}
            // The view works without the hub: made again, saying nothing.
            (_, Op::WatchStatus) => lose(model, Held::Status, None, fx),
            (_, Op::WatchInbox) => lose(model, Held::Inbox, None, fx),
            _ => model.error = Some(format!("{} was refused: {name}", said(model, &op))),
        },
        // A hub of another build: the status watch is made again, saying
        // nothing, so marks come back with a hub of this build; any other
        // daemon's ends the frontend.
        Reply::Mismatched if op == Op::WatchStatus => lose(model, Held::Status, None, fx),
        Reply::Mismatched if op == Op::WatchInbox => lose(model, Held::Inbox, None, fx),
        Reply::Mismatched => fx.push(Effect::Exit(Some(MISMATCHED.into()))),
        Reply::Failed(why) => match op {
            Op::Attach(path) => lose(model, Held::Attach(path), Some(&why), fx),
            Op::WatchTree => lose(model, Held::Tree, Some(&why), fx),
            Op::WatchView => lose(model, Held::View, Some(&why), fx),
            Op::WatchStatus => lose(model, Held::Status, Some(&why), fx),
            Op::WatchInbox => lose(model, Held::Inbox, Some(&why), fx),
            _ => model.error = Some(format!("{} failed: {why}", said(model, &op))),
        },
    }
}

/// The hub answered `latest` of the report of the session at `path`: its
/// summary is kept while the session is still done and unseen, its done not
/// owing the report, and the report not at or before its turn's start.
/// Anything else, a value that is no report's, a refusal or a failure, says
/// nothing:
/// the detail line is a nicety, and the view works without the hub.
fn report_answered(model: &mut Model, path: &Path, reply: &Reply) {
    let done = model.activity(path) == Some(Activity::Done)
        && model.is_unseen(path)
        && !model.unreported.contains(path);
    let entry = match reply {
        Reply::Value(entry) => entry,
        Reply::Refused(_) | Reply::Failed(_) | Reply::Mismatched => return,
    };
    let seq = entry.get("seq").and_then(serde_json::Value::as_u64);
    let older = match (model.turns.get(path), seq) {
        (Some(turn), Some(seq)) => seq <= turn.0,
        (Some(_), None) => true,
        (None, _) => false,
    };
    let summary = entry
        .get("value")
        .and_then(|v| v.get("summary"))
        .filter(|_| !older);
    if let Some(summary) = summary.and_then(serde_json::Value::as_str).filter(|_| done) {
        model.summaries.insert(path.clone(), summary.to_string());
    }
}

/// The workspaces refusal the frontend acts on that wire names `name`, by the
/// name workspaces' own contract gives it.
fn workspaces_refusal(name: &str) -> Option<Refused> {
    [Refused::Unknown, Refused::NotRunning].into_iter().find(
        |why| matches!(fault(Error::Refused(*why)), Fault::Refused { name: n, .. } if n == name),
    )
}

/// The start of what the foot says while a watch of `part` is being made again.
fn unreached(part: &str) -> String {
    format!("cannot reach {part}")
}

/// The part a watch is of; an attach is shown by its pane, not the foot.
fn part_watched(held: &Held) -> Option<&'static str> {
    match held {
        Held::View => Some("the mux"),
        Held::Tree => Some("workspaces"),
        Held::Attach(_) | Held::Status | Held::Inbox => None,
    }
}

/// Whether the foot says a watch's part is unreached.
fn is_unreached(error: &str) -> bool {
    [Held::View, Held::Tree]
        .iter()
        .filter_map(part_watched)
        .any(|part| error.starts_with(&unreached(part)))
}

/// The watch of `part` is back: the foot no longer says it is unreached.
fn reached(model: &mut Model, part: &str) {
    if model
        .error
        .as_ref()
        .is_some_and(|e| e.starts_with(&unreached(part)))
    {
        model.error = None;
    }
}

/// A call as the foot says it, by labels.
fn said(model: &Model, op: &Op) -> String {
    let l = |p: &Path| model.label_of(p).to_string();
    match op {
        Op::WatchView => "the view watch".into(),
        Op::WatchTree => "the tree watch".into(),
        Op::WatchStatus => "the status watch".into(),
        Op::WatchInbox => "the inbox watch".into(),
        Op::Publish { topic, .. } => format!("publish {} of {}", topic.name, l(&topic.owner)),
        Op::Open(p) => format!("open {}", l(p)),
        Op::Close(p) => format!("close {}", l(p)),
        Op::Arrange(p, _) => format!("arrange {}", l(p)),
        Op::Make { label, .. } => format!("make {label}"),
        Op::Start { parent, label, .. } => format!("start {label} in {}", l(parent)),
        Op::Run { path, .. } => format!("run {}", l(path)),
        Op::Rename { path, label } => format!("rename {} to {label}", l(path)),
        Op::End(p) => format!("end {}", l(p)),
        Op::Send { path, .. } => format!("send to {}", l(path)),
        Op::Resize { path, .. } => format!("resize {}", l(path)),
        Op::Attach(p) => format!("attach {}", l(p)),
        Op::LatestReport(p) => format!("the report of {}", l(p)),
    }
}

/// A held stream ended: it is made again after a wait twice the last, from
/// 100 ms up to 5 s. An attach is made again only while its process runs; a
/// watch says at the foot that its part is unreached, and `why` when known.
fn lose(model: &mut Model, held: Held, why: Option<&str>, fx: &mut Vec<Effect>) {
    if let Held::Attach(path) = &held {
        let running = model.status(path) == Some(Status::Running);
        match model.screens.get_mut(path) {
            Some(pane) if running && matches!(pane.state, PaneState::Live | PaneState::Stale) => {
                pane.state = PaneState::Stale;
            }
            _ => return,
        }
    }
    if held == Held::Tree {
        // What the tree held may have changed unseen: trust it again at `Live`.
        model.incoming.get_or_insert_default();
    }
    if held == Held::Status {
        // Nothing is marked until a subscription is live again.
        model.hearing.get_or_insert_default();
    }
    if held == Held::Inbox {
        // What the inbox held may have changed unseen: taken whole at `Live`.
        model.inbox_incoming.get_or_insert_default();
    }
    if let Some(part) = part_watched(&held) {
        let unreached = unreached(part);
        model.error = Some(match why {
            Some(why) => format!("{unreached}: {why}; retrying"),
            None => format!("{unreached}; retrying"),
        });
    }
    let wait = model
        .retries
        .get(&held)
        .map_or(FIRST_WAIT, |r| (r.wait * 2).min(LAST_WAIT));
    model.retries.insert(
        held,
        Retry {
            wait,
            at: Wait::Asked,
        },
    );
    // The time is not known here: ask for a tick now, and wait from it.
    fx.push(Effect::Wake(0));
}

/// The time is `now`: each wait just asked for starts, and each one due is
/// made again.
fn on_tick(model: &mut Model, now: u64, fx: &mut Vec<Effect>) {
    model.now = now;
    if model.inbox_shown() {
        // The ages of the items are drawn from it.
        fx.push(Effect::Draw);
    }
    let mut due = Vec::new();
    for (held, retry) in &mut model.retries {
        match retry.at {
            Wait::Asked => {
                retry.at = Wait::Due(now + retry.wait);
                fx.push(Effect::Wake(retry.wait));
            }
            Wait::Due(at) if at <= now => {
                retry.at = Wait::Made;
                due.push(held.clone());
            }
            Wait::Due(_) | Wait::Made => {}
        }
    }
    for held in due {
        match held {
            Held::Attach(path) => {
                let stale = model
                    .screens
                    .get(&path)
                    .is_some_and(|p| p.state == PaneState::Stale);
                if stale && model.status(&path) == Some(Status::Running) {
                    fx.push(Effect::Call(Op::Attach(path)));
                } else {
                    model.retries.remove(&Held::Attach(path));
                }
            }
            Held::Tree => {
                model.incoming = Some(Tree::default());
                fx.push(Effect::Call(Op::WatchTree));
            }
            Held::View => fx.push(Effect::Call(Op::WatchView)),
            Held::Status => {
                model.hearing = Some(std::collections::BTreeMap::new());
                fx.push(Effect::Call(Op::WatchStatus));
            }
            Held::Inbox => {
                model.inbox_incoming = Some(inbox::Held::default());
                fx.push(Effect::Call(Op::WatchInbox));
            }
        }
    }
}

/// Each tab the tree shows as a process gives way to its home tab: the home
/// tab opens unless the view holds it, then the process's closes, once while
/// the view holds it; the one shown shows its home tab, its session seated and
/// the process in focus.
fn give_way(model: &mut Model, fx: &mut Vec<Effect>) {
    if model.incoming.is_some() {
        return;
    }
    let tabs: Vec<Path> = model.view.paths().into_iter().cloned().collect();
    let mut opened = BTreeSet::new();
    for tab in tabs {
        if !model.tree.processes.contains_key(&tab) || model.giving_way.contains_key(&tab) {
            continue;
        }
        let home = model.home(&tab);
        if model.shown.as_ref() == Some(&tab) {
            if let Some(session) = model.session_holding(&home, &tab) {
                model.seats.insert(home.clone(), session);
            }
            model.focus.insert(home.clone(), tab.clone());
            if model.view.holds(&home) {
                model.showing = None;
                model.shown = Some(home.clone());
            } else {
                model.showing = Some(home.clone());
            }
        }
        if !model.view.holds(&home) && opened.insert(home.clone()) {
            fx.push(Effect::Call(Op::Open(home)));
        }
        model.giving_way.insert(tab.clone(), false);
        fx.push(Effect::Call(Op::Close(tab)));
    }
}

/// Moves off a tab that is hidden, opens `/` when no tab is left to show, and
/// keeps the panel's selection on a row.
fn follow_tree(model: &mut Model, fx: &mut Vec<Effect>) {
    let tabs: Vec<Path> = model.tabs().into_iter().cloned().collect();
    let view = model.view.paths();
    if !model.shown.as_ref().is_some_and(|s| tabs.contains(s)) {
        let at = model
            .shown
            .as_ref()
            .and_then(|s| view.iter().position(|t| *t == s))
            .unwrap_or(0);
        let next = view.iter().skip(at).copied().find(|t| tabs.contains(t));
        model.shown = next.or(tabs.first()).cloned();
    }
    if tabs.is_empty() && !view.is_empty() && model.showing.is_none() && !model.root_asked {
        model.root_asked = true;
        model.showing = Some(Path::root());
        fx.push(Effect::Call(Op::Open(Path::root())));
    }
    let last = model.rows().len().saturating_sub(1);
    model.panel.selected = model.panel.selected.min(last);
}

/// Lays out the tab shown again: places what just arrived in an arranged tab,
/// attaches what is newly drawn, detaches what no longer is, and keeps focus on
/// a drawn process. When this frontend is in use or its layout changed, resizes
/// each running process drawn whose size differs from its area, unless that
/// size is already asked.
fn sync(model: &mut Model, in_use: bool, fx: &mut Vec<Effect>) {
    give_way(model, fx);
    follow_tree(model, fx);
    // A new seat already has the place of the session it took, unless hidden.
    if let (Some(new), Some(tab)) = (model.arrived.clone(), model.shown.clone())
        && model.draws(&tab).paths().contains(&new)
        && !model
            .seated(&tab)
            .is_some_and(|a| a.holds(&new) && !a.hidden.contains(&new))
        && let Some(placed) = model.placed(&new)
    {
        arrange(model, &tab, Some(placed), fx);
    }
    refocus(model);
    let layout: Vec<(Path, Area)> = model.layout().map(|l| l.drawn).unwrap_or_default();
    let resizes = in_use || layout != model.laid;
    model.laid.clone_from(&layout);
    let restarted = std::mem::take(&mut model.restarted);

    let gone: Vec<Path> = model
        .screens
        .keys()
        .filter(|p| !layout.iter().any(|(q, _)| q == *p))
        .cloned()
        .collect();
    for path in gone {
        if let Some(pane) = model.screens.remove(&path)
            && matches!(pane.state, PaneState::Live | PaneState::Stale)
        {
            fx.push(Effect::Detach(path.clone()));
        }
        model.asked.remove(&path);
        model.retries.remove(&Held::Attach(path));
    }

    for (path, area) in &layout {
        // An area always has a row and a column, so it always has a size.
        let Some(size) = size_of(area) else {
            continue;
        };
        let status = model.status(path).unwrap_or(Status::Running);
        let state = model.screens.get(path).map(|p| p.state);
        let fresh = match (state, status) {
            (None, Status::Running) => Some(PaneState::Live),
            (None, Status::Exited(code)) => Some(PaneState::Exited(code)),
            (None | Some(PaneState::Live | PaneState::Stale), Status::Saved) => {
                Some(PaneState::Saved)
            }
            (Some(_), Status::Running) if restarted.contains(path) => Some(PaneState::Live),
            _ => None,
        };
        if let Some(fresh) = fresh {
            if matches!(state, Some(PaneState::Live | PaneState::Stale)) {
                fx.push(Effect::Detach(path.clone()));
            }
            model.screens.insert(path.clone(), Pane::new(size, fresh));
            if fresh != PaneState::Saved {
                fx.push(Effect::Call(Op::Attach(path.clone())));
            }
            if fresh == PaneState::Live {
                // Its size is not known until its screen comes: ask for its area.
                model.asked.insert(path.clone(), size);
                fx.push(Effect::Call(Op::Resize {
                    path: path.clone(),
                    size,
                }));
            }
            continue;
        }
        let Some(pane) = model.screens.get_mut(path) else {
            continue;
        };
        match (pane.state, status) {
            (PaneState::Live | PaneState::Stale, Status::Exited(code)) => {
                pane.state = PaneState::Exited(code);
            }
            (PaneState::Live | PaneState::Stale, Status::Running)
                if resizes && pane.size() != Some(size) && model.asked.get(path) != Some(&size) =>
            {
                model.asked.insert(path.clone(), size);
                fx.push(Effect::Call(Op::Resize {
                    path: path.clone(),
                    size,
                }));
            }
            _ => {}
        }
    }
}

/// Keeps focus on a process the tab shown draws, as it draws them zooming
/// none: what just arrived takes it, and one that leaves gives it to the next
/// in label order. Then drops each zoom whose pane is no longer its tab's
/// focus, or no longer drawn in the tab shown.
fn refocus(model: &mut Model) {
    let layout = model.layout_with(None).map(|l| l.drawn).unwrap_or_default();
    let drawn = model.ordered(layout.into_iter().map(|(p, _)| p));
    let drawn = drawn.paths();
    let arrived = model.arrived.take();
    let Some(tab) = model.shown.clone() else {
        return;
    };
    if let Some(arrived) = arrived
        && drawn.contains(&arrived)
    {
        model.focus.insert(tab.clone(), arrived);
    }
    match model.focus.get(&tab) {
        Some(focus) if drawn.contains(focus) => {}
        old => {
            // The next after where the old focus goes in label order.
            let next = old
                .and_then(|old| {
                    let around = model.ordered(drawn.iter().chain([old]).cloned());
                    let at = around.paths().iter().position(|p| p == old)?;
                    around.paths()[at + 1..].first().cloned()
                })
                .or(drawn.first().cloned());
            match next {
                Some(next) => model.focus.insert(tab.clone(), next),
                None => model.focus.remove(&tab),
            };
        }
    }
    let focus = model.focus.clone();
    model.zoomed.retain(|zoomed_tab, pane| {
        focus.get(zoomed_tab) == Some(pane) && (*zoomed_tab != tab || drawn.contains(pane))
    });
}

/// What the hub's subscription sent: of each `status`, the activity it holds,
/// gathered until `Live` and then taken whole, and each change after it as
/// it comes. A `Live` compares what was gathered with what was held; the
/// first is no news.
fn on_heard(model: &mut Model, event: hub::Event) {
    let is_status = |topic: &wire::Topic| Name::parse("status").is_ok_and(|n| topic.name == n);
    let (owner, heard) = match event {
        hub::Event::Published { topic, entry } if is_status(&topic) => (
            topic.owner,
            Activity::read(&entry.value).map(|activity| Stated {
                activity,
                time: entry.time,
                starts: Activity::starts_turn(&entry.value).then_some(entry.seq),
                waiting_on: Activity::waiting_on(&entry.value),
                owes_report: Activity::owes_report(&entry.value),
            }),
        ),
        hub::Event::Removed { topic, .. } if is_status(&topic) => (topic.owner, None),
        hub::Event::Live(_) => {
            let Some(heard) = model.hearing.take() else {
                return;
            };
            // Live again: the next loss waits from the start.
            model.retries.remove(&Held::Status);
            let news = std::mem::replace(&mut model.listened, true);
            let held = std::mem::take(&mut model.activities);
            let owners: BTreeSet<&Path> = held.keys().chain(heard.keys()).collect();
            for owner in owners {
                let old = held.get(owner).copied();
                turned(model, owner, heard.get(owner));
                let new = heard.get(owner).map(|s| (s.activity, s.time));
                moved(model, owner, old, new, news);
            }
            age_snapshot(model, &held, &heard);
            model.waiting = (heard.iter())
                .filter_map(|(p, s)| Some((p.clone(), s.waiting_on.clone()?)))
                .collect();
            model.activities = heard.into_iter().map(|(p, s)| (p, s.activity)).collect();
            settle_statuses(model);
            return;
        }
        _ => return,
    };
    if let Some(hearing) = &mut model.hearing {
        match heard {
            Some(heard) => hearing.insert(owner, heard),
            None => hearing.remove(&owner),
        };
        return;
    }
    let old = model.activities.get(&owner).copied();
    turned(model, &owner, heard.as_ref());
    moved(
        model,
        &owner,
        old,
        heard.as_ref().map(|s| (s.activity, s.time)),
        true,
    );
    match heard.as_ref().and_then(|s| s.waiting_on.clone()) {
        Some(tool) => model.waiting.insert(owner.clone(), tool),
        None => model.waiting.remove(&owner),
    };
    match heard {
        Some(stated) => model.activities.insert(owner, stated.activity),
        None => model.activities.remove(&owner),
    };
    settle_statuses(model);
}

/// What a status heard of `path` says of its report: a done that owes it is
/// kept so, and a status that starts a turn, whatever came before it, has
/// its sequence kept, so a report at or before it, as the bridge judges one,
/// is an older turn's.
fn turned(model: &mut Model, path: &Path, stated: Option<&Stated>) {
    if stated.is_some_and(|s| s.owes_report) {
        model.unreported.insert(path.clone());
    } else {
        model.unreported.remove(path);
    }
    match stated {
        None => {
            model.turns.remove(path);
        }
        Some(Stated {
            starts: Some(seq), ..
        }) => {
            model.turns.insert(path.clone(), *seq);
        }
        Some(_) => {}
    }
}

/// The ages a snapshot gives, the view's clock and the hub's never compared:
/// each session whose activity it changes, or first gives, changed as much
/// before now as its hub time is before the newest in the snapshot; one it
/// leaves as it was keeps its age, and one it lacks has none.
fn age_snapshot(
    model: &mut Model,
    held: &std::collections::BTreeMap<Path, Activity>,
    heard: &std::collections::BTreeMap<Path, Stated>,
) {
    let newest = heard.values().map(|s| s.time.0).max().unwrap_or(0);
    let now = signed(model.now);
    model.changed.retain(|path, _| heard.contains_key(path));
    for (path, stated) in heard {
        if held.get(path) == Some(&stated.activity) && model.changed.contains_key(path) {
            continue;
        }
        let older = newest.saturating_sub(stated.time.0) / 1_000_000;
        model
            .changed
            .insert(path.clone(), now.saturating_sub(older));
    }
}

/// The session at `path` went from `old` to `new`, heard at the hub's time
/// with it: one that moves on is no longer unseen nor owed; when it is `news`
/// and `is_news` says so, it is told now if the tree shows it running, and
/// otherwise owed until it does.
fn moved(
    model: &mut Model,
    path: &Path,
    old: Option<Activity>,
    new: Option<(Activity, hub::Time)>,
    news: bool,
) {
    let activity = new.map(|(a, _)| a);
    if old != activity {
        if news && activity.is_some() {
            flash(model, path);
        }
        model.unseen.remove(path);
        model.owed.remove(path);
        match activity {
            Some(_) => model.changed.insert(path.clone(), signed(model.now)),
            None => model.changed.remove(path),
        };
    }
    let Some((activity, time)) = new.filter(|_| news && is_news(old, activity)) else {
        return;
    };
    if model.is_running_session(path) {
        tell(model, path, activity, time);
    } else {
        model.owed.insert(path.clone(), time);
    }
}

/// The least time, in the hub's nanoseconds, between two nudges of one
/// session for one activity.
const NUDGE_GAP: i64 = 30_000_000_000;

/// News of the running session at `path` moving into `activity` at the hub's
/// `time`: unless the user is looking at it, a done or failed is unseen, and
/// the user is nudged at the step's end, but not again for the same session
/// and activity within `NUDGE_GAP` after the last; one at an earlier hub
/// time than the last, the hub's clock stepped back, is nudged.
fn tell(model: &mut Model, path: &Path, activity: Activity, time: hub::Time) {
    if looked_at(model, path) {
        return;
    }
    if matches!(activity, Activity::Done | Activity::Failed) {
        model.unseen.insert(path.clone());
    }
    if activity == Activity::Done && !model.unreported.contains(path) {
        model.fetching.push(path.clone());
    }
    let key = (path.clone(), activity);
    let recent = model
        .nudged
        .get(&key)
        .is_some_and(|last| (0..NUDGE_GAP).contains(&time.0.saturating_sub(last.0)));
    if !recent {
        model.nudged.insert(key, time);
        model.news.push((path.clone(), activity));
    }
}

/// What the statuses hold, after a change of them or of the tree: a session
/// the tree has stopped showing running holds no activity, nothing unseen,
/// owed or nudged, so it starts unmarked and nudges afresh when it runs
/// again; news owed to a session the tree now shows running is told, if it
/// still calls the user.
fn settle_statuses(model: &mut Model) {
    let running: BTreeSet<Path> = (model.tree.processes.keys())
        .filter(|path| model.is_running_session(path))
        .cloned()
        .collect();
    let was = std::mem::replace(&mut model.running, running);
    for path in was.difference(&model.running) {
        model.activities.remove(path);
        model.unseen.remove(path);
        model.owed.remove(path);
        model.changed.remove(path);
        model.waiting.remove(path);
        model.summaries.remove(path);
        model.unreported.remove(path);
        model.turns.remove(path);
        model.flashes.remove(path);
        model.toast.take_if(|t| t.about.as_ref() == Some(path));
        model.nudged.retain(|(p, _), _| p != path);
    }
    let due: Vec<(Path, hub::Time)> = (model.owed.iter())
        .filter(|(path, _)| model.running.contains(*path))
        .map(|(path, time)| (path.clone(), *time))
        .collect();
    for (path, time) in due {
        model.owed.remove(&path);
        if let Some(activity) = model.activities.get(&path).copied().filter(|a| a.calls()) {
            tell(model, &path, activity, time);
        }
    }
}

/// The text of one nudge for the news of a step: one session as
/// `<project>/<session>: <words>`, several as `<n> sessions: ` and each
/// `<project>/<session> <words>`; at most `NUDGE_CHARS` characters, a cut
/// one ending in `…`.
fn nudge_text(model: &Model, news: &[(Path, Activity)]) -> String {
    let named = |path: &Path| {
        let session = model.label_of(path);
        match model.project_of(path) {
            Some(project) => format!("{}/{session}", model.label_of(&project)),
            None => session.to_string(),
        }
    };
    let text = match news {
        [(path, activity)] => format!("{}: {}", named(path), activity.words()),
        _ => {
            let each: Vec<String> = (news.iter())
                .map(|(path, activity)| format!("{} {}", named(path), activity.words()))
                .collect();
            format!("{} sessions: {}", news.len(), each.join(", "))
        }
    };
    if text.chars().count() <= NUDGE_CHARS {
        return text;
    }
    let cut: String = text.chars().take(NUDGE_CHARS - 1).collect();
    format!("{cut}\u{2026}")
}

/// The most characters a nudge's text has.
const NUDGE_CHARS: usize = 100;

/// Whether the user is looking at `path`: the focus of the tab shown.
fn looked_at(model: &Model, path: &Path) -> bool {
    model.focus() == Some(path)
}

/// The focus of the tab shown is seen, and a summary kept for a session no
/// longer unseen goes.
fn look(model: &mut Model) {
    if let Some(focus) = model.focus().cloned() {
        model.unseen.remove(&focus);
    }
    let unseen = &model.unseen;
    model.summaries.retain(|path, _| unseen.contains(path));
}

/// Goes to the next session that calls the user, after the focus in label
/// order, the first after the last: among those waiting, or with none, those
/// done or failed unseen; as its panel row chosen.
fn jump(model: &mut Model, fx: &mut Vec<Effect>) {
    let sessions: Vec<(Path, Activity)> = model
        .tree
        .processes
        .keys()
        .filter_map(|path| Some((path.clone(), model.activity(path)?)))
        .collect();
    let waiting = sessions
        .iter()
        .filter(|(_, a)| *a == Activity::Waiting)
        .map(|(path, _)| path.clone());
    let unseen = sessions
        .iter()
        .filter(|(path, a)| a.calls() && model.is_unseen(path))
        .map(|(path, _)| path.clone());
    let waiting = model.ordered(waiting);
    let calling = if waiting.paths().is_empty() {
        model.ordered(unseen)
    } else {
        waiting
    };
    let calling = calling.paths();
    let after = model.focus().cloned().and_then(|focus| {
        let around = model.ordered(calling.iter().cloned().chain([focus.clone()]));
        let at = around.paths().iter().position(|p| *p == focus)?;
        around.paths()[at + 1..].first().cloned()
    });
    match after.or_else(|| calling.first().cloned()) {
        Some(next) => choose_row(model, next, fx),
        None => model.error = Some("no session needs you".into()),
    }
}

/// A key on the inbox screen: arrows move over the items, a number sends the
/// item selected to that project, `/` finds one by its label, `d` dismisses
/// it, Enter finishes its cut send or opens its first link, `r` runs the
/// intake when it is stopped, and Esc leaves.
fn in_inbox(model: &mut Model, selected: usize, key: &KeyEvent, fx: &mut Vec<Effect>) {
    let items = model.unsorted();
    let selected = selected.min(items.len().saturating_sub(1));
    model.mode = Mode::Inbox { selected };
    let item = items.get(selected);
    match key.code {
        KeyCode::Up => {
            model.mode = Mode::Inbox {
                selected: selected.saturating_sub(1),
            };
        }
        KeyCode::Down if selected + 1 < items.len() => {
            model.mode = Mode::Inbox {
                selected: selected + 1,
            };
        }
        KeyCode::Esc => model.mode = Mode::Work,
        KeyCode::Char('/') => model.mode = Mode::Line(Field::SendTo { selected }, String::new()),
        KeyCode::Char(c @ '1'..='9') => {
            let n = c as usize - '1' as usize;
            if let Some(to) = model.send_targets().get(n).cloned() {
                send_item(model, selected, &to, fx);
            }
        }
        KeyCode::Char('d') => sort_item(model, selected, None, fx),
        KeyCode::Enter => match item {
            Some((_, _, inbox::Intake::Sending { to, .. })) => {
                let to = to.clone();
                send_item(model, selected, &to, fx);
            }
            Some((_, _, intake)) => {
                // A link came from outside: only a web page is opened, never
                // a file, another scheme or what an opener reads as an option.
                let link = intake.item().and_then(|i| i.links.first());
                let web = |l: &&String| l.starts_with("https://") || l.starts_with("http://");
                if let Some(link) = link.filter(web) {
                    fx.push(Effect::Open(link.clone()));
                }
            }
            None => {}
        },
        KeyCode::Char('r') if model.intake_stopped() => {
            if let Some(intake) = model.intake() {
                let path = intake.path.clone();
                fx.push(Effect::Call(Op::Run { path, size: None }));
            }
        }
        _ => {}
    }
}

/// The filter typed at the foot: sends the item at `selected` to the first
/// project, in the panel's order, whose label holds `text`, whatever its case.
/// An empty filter, which every label holds, sends nothing: the item goes
/// only where the user named.
fn send_to_match(model: &mut Model, selected: usize, text: &str, fx: &mut Vec<Effect>) {
    model.mode = Mode::Inbox { selected };
    let wanted = text.trim().to_lowercase();
    if wanted.is_empty() {
        model.error = Some("type part of a project's name; nothing was sent".into());
        return;
    }
    let found = model
        .send_targets()
        .into_iter()
        .find(|p| model.label_of(p).to_lowercase().contains(&wanted));
    match found {
        Some(to) => send_item(model, selected, &to, fx),
        None => model.error = Some(format!("no project matches {text}; nothing was sent")),
    }
}

/// Sends the item at `selected` to the project `to`, or says why not.
fn send_item(model: &mut Model, selected: usize, to: &Path, fx: &mut Vec<Effect>) {
    sort_item(model, selected, Some(to), fx);
}

/// Sends the item at `selected` to the project `to`, or with none dismisses
/// it, or says why not. Only a project the tree holds is sent to, since the
/// hub takes a write to any owner. An item whose earlier send or dismiss is
/// still publishing is left alone: what the model holds of it is not yet
/// what that made it. A cut send to a project gone from the tree is
/// released first, as the transitions that follow it read it, but only once
/// the tree is live: before, every project is missing from it.
fn sort_item(model: &mut Model, selected: usize, to: Option<&Path>, fx: &mut Vec<Effect>) {
    let Some((_, id, intake)) = model.unsorted().into_iter().nth(selected) else {
        return;
    };
    if model.sorting.contains(&id) {
        model.error = Some("the hub has not answered this item's last change yet".into());
        return;
    }
    if let Some(to) = to
        && !model.is_project(to)
    {
        let to = model.label_of(to);
        model.error = Some(format!("{to} is no project now"));
        return;
    }
    // A tree not yet live holds no project, so it cannot tell a send stuck
    // to an ended project from a live one; the release waits for it.
    if let inbox::Intake::Sending { to: stuck, .. } = &intake
        && !model.is_project(stuck)
        && model.incoming.is_some()
    {
        model.error = Some("the projects are not loaded yet".into());
        return;
    }
    let mut out = Vec::new();
    let mut held = std::borrow::Cow::Borrowed(&model.inbox);
    if let inbox::Intake::Sending { to: stuck, .. } = &intake
        && !model.is_project(stuck)
        && let Ok(released) = inbox::release(&model.inbox, &id)
    {
        let after = held.to_mut();
        for (topic, value) in &released {
            match after.0.iter_mut().find(|(t, _)| t == topic) {
                Some((_, held)) => *held = value.clone(),
                None => after.0.push((topic.clone(), value.clone())),
            }
        }
        out = released;
    }
    let rest = match to {
        Some(to) => inbox::send(&held, &id, to, model.now),
        None => inbox::dismiss(&held, &id),
    };
    match rest {
        Ok(rest) => {
            out.extend(rest);
            if !out.is_empty() {
                model.sorting.insert(id);
            }
            publish(out, fx);
        }
        Err(why) => model.error = Some(refusal(model, &why)),
    }
}

/// The inbox's item `topic` is of: `intake/<item>` or `inbox/<item>`.
fn item_of(topic: &Topic) -> Option<inbox::ItemId> {
    match topic.name.segments() {
        [family, id] if ["intake", "inbox"].contains(&family.as_str()) => {
            inbox::ItemId::parse(id.as_str())
        }
        _ => None,
    }
}

/// A refusal of the inbox, naming a project by its label.
fn refusal(model: &Model, why: &inbox::Refused) -> String {
    match why {
        inbox::Refused::SendingElsewhere { to } => {
            format!("finish sending to {} first", model.label_of(to))
        }
        other => other.to_string(),
    }
}

/// Publishes the first of `out`, the rest to follow it in order.
fn publish(out: Vec<(Topic, serde_json::Value)>, fx: &mut Vec<Effect>) {
    let mut out = out.into_iter();
    if let Some((topic, value)) = out.next() {
        fx.push(Effect::Call(Op::Publish {
            topic,
            value,
            then: out.collect(),
        }));
    }
}

/// `topic` holds `value`: the next of `then` is published, or, with none
/// left, the foot says what was done.
fn published(
    model: &mut Model,
    topic: &Topic,
    value: &serde_json::Value,
    then: Vec<(Topic, serde_json::Value)>,
    fx: &mut Vec<Effect>,
) {
    if !then.is_empty() {
        publish(then, fx);
        return;
    }
    if topic.name.segments().first().map(Segment::as_str) != Some("intake") {
        return;
    }
    model.note = match serde_json::from_value(value.clone()) {
        Ok(inbox::Intake::Sent { to }) => Some(format!("sent to {}", model.label_of(&to))),
        Ok(inbox::Intake::Dismissed) => Some("dismissed".into()),
        _ => None,
    };
}

/// Whether `topic` is the inbox's: `intake/<item>` or `inbox/<item>`.
fn is_inbox_topic(topic: &Topic) -> bool {
    matches!(
        topic.name.segments(),
        [family, _] if ["intake", "inbox"].contains(&family.as_str())
    )
}

/// An event of the inbox's subscription: what it held is gathered until
/// `Live` and taken whole, and each change after it as it comes; every topic
/// but the inbox's is dropped.
fn on_inbox(model: &mut Model, event: hub::Event) {
    let held = model.inbox_incoming.as_mut().unwrap_or(&mut model.inbox);
    match event {
        hub::Event::Published { topic, entry } if is_inbox_topic(&topic) => {
            match held.0.iter_mut().find(|(t, _)| *t == topic) {
                Some((_, value)) => *value = entry.value,
                None => held.0.push((topic, entry.value)),
            }
        }
        hub::Event::Removed { topic, .. } => held.0.retain(|(t, _)| *t != topic),
        hub::Event::Live(_) => {
            if let Some(incoming) = model.inbox_incoming.take() {
                model.inbox = incoming;
            }
            model.retries.remove(&Held::Inbox);
        }
        hub::Event::Published { .. } | hub::Event::Declared { .. } => {}
    }
}

/// The item the inbox's selected row is on, if the inbox is open.
fn selected_item(model: &Model) -> Option<inbox::ItemId> {
    let (Mode::Inbox { selected } | Mode::Line(Field::SendTo { selected }, _)) = model.mode else {
        return None;
    };
    model
        .unsorted()
        .into_iter()
        .nth(selected)
        .map(|(_, id, _)| id)
}

/// Moves the inbox's selected row to `item`'s row, or, with it gone, keeps
/// it within the rows.
fn keep_selected(model: &mut Model, item: Option<inbox::ItemId>) {
    let items = model.unsorted();
    let at = |selected: usize| {
        item.as_ref()
            .and_then(|id| items.iter().position(|(_, i, _)| i == id))
            .unwrap_or(selected)
            .min(items.len().saturating_sub(1))
    };
    match &mut model.mode {
        Mode::Inbox { selected } | Mode::Line(Field::SendTo { selected }, _) => {
            *selected = at(*selected);
        }
        _ => {}
    }
}
