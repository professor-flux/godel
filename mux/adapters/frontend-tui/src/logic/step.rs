//! `start` and `step`: the frontend as a state machine. Pure: time arrives only
//! as `Input::Tick`, and every call, attach and exit is an `Effect`.

use std::collections::BTreeMap;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use mux::{
    Area, Arrangement, Direction, Layout, View, float, hide, move_pane, nudge, settle, tile,
};
use wire::{Fault, Path, Segment};
use workspaces::calls::fault;
use workspaces::{
    Command, Error, Event, Folder, Kind, MAX_COLS, MAX_ROWS, Output, Process, Refused, Size, Status,
};

use super::encode::{Modes, encode_key, encode_paste};
use super::model::{
    Effect, Field, Held, Input, Mode, Model, Op, PREFIX, Pane, PaneState, Reply, Retry, TermSize,
    Wait, viewed_arrangement,
};

/// The parts' names, the daemon's word and the board's, which no view takes.
const PARTS: [&str; 6] = ["hub", "workspaces", "mux", "bridge", "daemon", "board"];
/// The first wait before a lost stream is made again, in milliseconds.
const FIRST_WAIT: u64 = 100;
/// The longest wait.
const LAST_WAIT: u64 = 5000;
/// What a new session runs, by name: the bridge, which becomes the agent.
const SESSION_COMMAND: [&str; 3] = ["godel", "bridge", "claude"];

fn session_command() -> Command {
    let [program, args @ ..] = SESSION_COMMAND;
    args.iter()
        .fold(Command::new(program), |c, arg| c.arg(*arg))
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
    let effects = vec![Effect::Call(Op::WatchView), Effect::Call(Op::WatchTree)];
    Ok((Model::new(name, size, opened), effects))
}

/// The model after `input`, and what the edges are to do.
pub fn step(mut model: Model, input: Input) -> (Model, Vec<Effect>) {
    let mut fx = Vec::new();
    let mut lays_out = true;
    // The user typing, pasting or resizing the terminal makes this frontend
    // the one in use, which sets every drawn process's size.
    let in_use = matches!(input, Input::Key(_) | Input::Paste(_) | Input::Resized(_));
    if let Input::Answer(Op::Start { path, .. }, Reply::Refused(_) | Reply::Failed(_)) = &input
        && model.pending.as_ref() == Some(path)
    {
        model.pending = None;
    }
    match input {
        Input::Key(key) => {
            // A watch's part unreached stays said until the watch is back.
            if !model.error.as_ref().is_some_and(|e| is_unreached(e)) {
                model.error = None;
            }
            on_key(&mut model, key, &mut fx);
        }
        Input::Paste(text) => on_paste(&mut model, &text, &mut fx),
        Input::Resized(size) => model.size = size,
        Input::Output(path, output) => {
            lays_out = false;
            on_output(&mut model, &path, output);
        }
        Input::Watched(event) => on_watched(&mut model, event, &mut fx),
        Input::Viewed(view) => {
            model.retries.remove(&Held::View);
            reached(&mut model, "the mux");
            if view.tabs().is_empty() {
                fx.push(Effect::Call(Op::Open(Path::root())));
            }
            adopt(&mut model, view);
            // What it holds is done, and with no call out it stands; what is
            // left has a call out, so may be overtaken; see `arrange_answered`.
            model.arranging.retain(|tab, asked| {
                model.unanswered.contains_key(tab)
                    && asked.as_ref() != viewed_arrangement(&model.view, tab)
            });
            model.overtaken = model.arranging.keys().cloned().collect();
        }
        Input::Answer(op, reply) => on_answer(&mut model, op, reply, &mut fx),
        Input::Lost(held) => {
            lays_out = false;
            lose(&mut model, held, None, &mut fx);
        }
        Input::Mismatched => {
            fx.push(Effect::Exit(Some(
                "a godel daemon of another build answered: restart the daemon, \
                 then run godel again"
                    .into(),
            )));
            return (model, fx);
        }
        Input::Tick(now) => {
            on_tick(&mut model, now, &mut fx);
            return (model, fx);
        }
    }
    if lays_out {
        sync(&mut model, in_use, &mut fx);
    }
    fx.push(Effect::Draw);
    (model, fx)
}

/// The size a process in `area` is asked to have: the area's, clamped to
/// workspaces' bounds; always one, since an area has a row and a column.
fn size_of(area: &Area) -> Option<Size> {
    Size::new(area.rows.get().min(MAX_ROWS), area.cols.get().min(MAX_COLS))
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

fn send(model: &Model, bytes: impl FnOnce(Modes) -> Option<Vec<u8>>, fx: &mut Vec<Effect>) {
    if let Some(path) = focus_taking_input(model)
        && let Some(bytes) = bytes(modes(model, &path))
    {
        fx.push(Effect::Call(Op::Send { path, bytes }));
    }
}

fn on_key(model: &mut Model, key: KeyEvent, fx: &mut Vec<Effect>) {
    if key.kind == KeyEventKind::Release {
        return;
    }
    match std::mem::replace(&mut model.mode, Mode::Work) {
        Mode::Work if is_prefix(&key) => model.mode = Mode::Prefix,
        Mode::Work => send(model, |m| encode_key(&key, m), fx),
        Mode::Prefix if is_prefix(&key) => send(model, |m| encode_key(&key, m), fx),
        Mode::Prefix => action(model, &key, fx),
        Mode::InPanel => in_panel(model, &key, fx),
        Mode::Arrange => in_arrange(model, &key, fx),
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
        (KeyCode::Enter, Some(row)) => {
            let session = model
                .tree
                .get(&row)
                .is_some_and(|p| p.kind == Kind::Session);
            if model.hidden().contains(&&row) {
                model.mode = Mode::Work;
                if let (Some(tab), Some(placed)) = (model.shown.clone(), model.placed(&row)) {
                    arrange(model, &tab, Some(placed), fx);
                }
            } else if row.is_root() || session {
                model.mode = Mode::Work;
                fx.push(Effect::Call(Op::Open(row)));
            }
        }
        (KeyCode::Char('e'), Some(row)) if !row.is_root() => confirm_end(model, &row),
        _ => {}
    }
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
        (KeyCode::Char('d'), Some(tab), _) => arrange(model, &tab, None, fx),
        (KeyCode::Char('h'), Some(tab), Some(focus)) => {
            let hidden = hide(&current(model, &tab), &focus);
            arrange(model, &tab, Some(hidden), fx);
        }
        (KeyCode::Char('f'), Some(tab), Some(focus)) => {
            let from = current(model, &tab);
            let changed = if floats(&from, &focus) {
                tile(&from, &focus)
            } else {
                float(&from, &focus, model.area())
            };
            arrange(model, &tab, Some(changed), fx);
        }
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
    let processes = model.draws(tab);
    match model.arrangement(tab) {
        Some(arrangement) => settle(arrangement, tab, &processes),
        None => mux::adopt(tab, &processes),
    }
}

/// Asks that `tab` be arranged so, and draws it so meanwhile; moves faster
/// than the watch build on it. The mux sends no view for a change of nothing,
/// so none is asked. A view seen before this call cannot have overtaken it.
fn arrange(model: &mut Model, tab: &Path, arrangement: Option<Arrangement>, fx: &mut Vec<Effect>) {
    if model.arrangement(tab) == arrangement.as_ref() {
        return;
    }
    model.overtaken.remove(tab);
    *model.unanswered.entry(tab.clone()).or_default() += 1;
    model.arranging.insert(tab.clone(), arrangement.clone());
    fx.push(Effect::Call(Op::Arrange(tab.clone(), arrangement)));
}

fn toggle_fold(model: &mut Model, row: Path) {
    if !model.panel.folded.remove(&row) {
        model.panel.folded.insert(row);
    }
}

/// Asks to end `path` and every process below it.
fn confirm_end(model: &mut Model, path: &Path) {
    let list = model
        .tree
        .keys()
        .filter(|p| p.is_at_or_below(path))
        .cloned()
        .collect();
    model.mode = Mode::Confirm(list);
}

/// An action: the key after the prefix. Any key it does not bind cancels.
fn action(model: &mut Model, key: &KeyEvent, fx: &mut Vec<Effect>) {
    let KeyCode::Char(c) = key.code else { return };
    if key.modifiers != KeyModifiers::NONE {
        return;
    }
    let shown = model.shown.clone();
    let focus = model.focus().cloned();
    match (c, shown, focus) {
        ('a', _, _) => model.mode = Mode::Line(Field::SessionName, String::new()),
        ('p', _, _) => {
            model.panel.shown = true;
            model.panel.selected = shown_row(model);
            model.mode = Mode::InPanel;
        }
        ('f', _, _) => model.panel.shown = !model.panel.shown,
        ('c', Some(tab), _) => fx.push(Effect::Call(Op::Close(tab))),
        ('t', Some(tab), _) => {
            let tabs = model.tabs();
            let at = tabs.iter().position(|t| **t == tab).map_or(0, |i| i + 1);
            model.shown = tabs.get(at % tabs.len().max(1)).map(|t| (*t).clone());
        }
        ('m', Some(_), _) => model.mode = Mode::Arrange,
        ('n', Some(tab), Some(focus)) => {
            let drawn = drawn(model);
            let at = drawn.iter().position(|p| *p == focus).map_or(0, |i| i + 1);
            if let Some(next) = drawn.get(at % drawn.len().max(1)) {
                model.focus.insert(tab, next.clone());
            }
        }
        ('s', Some(tab), _) => model.mode = Mode::Line(Field::Process(tab), String::new()),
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
        ('e', _, Some(focus)) => confirm_end(model, &focus),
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

/// The processes drawn in the tab shown, in tree order.
fn drawn(model: &Model) -> Vec<Path> {
    let mut drawn: Vec<Path> = model
        .layout()
        .map(|l| l.drawn.into_iter().map(|(p, _)| p).collect())
        .unwrap_or_default();
    drawn.sort();
    drawn
}

/// The area `layout` draws `path` in, if it draws it.
fn area_of(layout: &Layout, path: &Path) -> Option<Area> {
    layout
        .drawn
        .iter()
        .find(|(p, _)| p == path)
        .map(|(_, a)| *a)
}

/// The line typed is done.
fn line_done(model: &mut Model, field: Field, text: &str, fx: &mut Vec<Effect>) {
    match field {
        Field::Process(tab) => start_line(model, &tab, text, fx),
        Field::SessionName => match Segment::new(text) {
            Ok(name) => {
                let folder = model.opened.as_path().display().to_string();
                model.mode = Mode::Line(Field::SessionFolder(name), folder);
            }
            Err(_) => model.error = Some(format!("{text:?} is not a session name")),
        },
        Field::SessionFolder(name) => match Folder::parse(text) {
            Ok(folder) => {
                let path = Path::root().child(name);
                model.pending = Some(path.clone());
                fx.push(Effect::Call(Op::Start {
                    path,
                    command: session_command(),
                    kind: Kind::Session,
                    folder: Some(folder),
                    size: size_of(&model.area()),
                }));
            }
            Err(_) => model.error = Some(format!("{text:?} is not an absolute folder")),
        },
    }
}

/// A start from the typed line: its first word names the process, the rest
/// is its command.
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
    let Ok(segment) = Segment::new(name.as_str()) else {
        model.error = Some(format!("{name:?} is not a process name"));
        return;
    };
    let path = workspace.child(segment);
    let size = model
        .layout_with(Some(&path))
        .and_then(|l| area_of(&l, &path))
        .and_then(|a| size_of(&a));
    let command = args
        .iter()
        .fold(Command::new(program.as_str()), |c, arg| c.arg(arg.as_str()));
    model.pending = Some(path.clone());
    fx.push(Effect::Call(Op::Start {
        path,
        command,
        kind: Kind::Plain,
        folder: None,
        size,
    }));
}

fn on_paste(model: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    match &mut model.mode {
        Mode::Work => send(model, |m| Some(encode_paste(text, m)), fx),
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

/// What was pending, if the tree now shows it.
fn arrive(model: &mut Model) {
    if model
        .pending
        .as_ref()
        .is_some_and(|p| model.tree.contains_key(p))
    {
        model.arrived = model.pending.take();
    }
}

fn on_watched(model: &mut Model, event: Event, fx: &mut Vec<Effect>) {
    match event {
        Event::Changed(process) => {
            if let Some(incoming) = &mut model.incoming {
                incoming.insert(process.path.clone(), process);
            } else {
                if runs_again(model.tree.get(&process.path), &process) {
                    model.restarted.insert(process.path.clone());
                }
                model.tree.insert(process.path.clone(), process);
                arrive(model);
            }
        }
        Event::Ended(path) => {
            model
                .incoming
                .as_mut()
                .unwrap_or(&mut model.tree)
                .remove(&path);
            model.panel.folded.remove(&path);
            // Only an end closes a tab: a path merely missing from the tree
            // may be saved and not read yet, or a holder not read.
            if model.incoming.is_none() && model.view.holds(&path) {
                fx.push(Effect::Call(Op::Close(path)));
            }
        }
        Event::Live => {
            if let Some(tree) = model.incoming.take() {
                for (path, process) in &tree {
                    if runs_again(model.tree.get(path), process) {
                        model.restarted.insert(path.clone());
                    }
                }
                model.tree = tree;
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
/// only the view then, so with none left unanswered the next view stands
/// whether it holds this value or not. If the last call was not stored, or a
/// view came while it was out and may be the last there is, the view is what
/// is true now.
fn arrange_answered(model: &mut Model, tab: &Path, stored: bool) {
    let left = model.unanswered.remove(tab).unwrap_or(1).saturating_sub(1);
    if left > 0 {
        model.unanswered.insert(tab.clone(), left);
    } else if model.overtaken.remove(tab) || !stored {
        model.arranging.remove(tab);
    }
}

fn on_answer(model: &mut Model, op: Op, reply: Reply, fx: &mut Vec<Effect>) {
    if let Op::Arrange(tab, _) = &op {
        arrange_answered(model, tab, matches!(reply, Reply::Value(_)));
    }
    match reply {
        Reply::Value(value) => {
            // A session's tab opens once it has started.
            if let Op::Start {
                path,
                kind: Kind::Session,
                ..
            } = &op
            {
                fx.push(Effect::Call(Op::Open(path.clone())));
            }
            // The view comes only from its watch, whose views are in order;
            // an answer may be older than the one watched last.
            if let Op::Open(tab) = op {
                match serde_json::from_value::<View>(value) {
                    Ok(_) if model.view.holds(&tab) => {
                        model.showing = None;
                        model.shown = Some(tab);
                    }
                    Ok(_) => model.showing = Some(tab),
                    Err(why) => {
                        model.error =
                            Some(format!("open {tab} answered what is not a view: {why}"));
                    }
                }
            }
        }
        Reply::Refused(name) => match (workspaces_refusal(&name), &op) {
            (
                Some(Refused::Unknown),
                Op::Attach(path)
                | Op::Send { path, .. }
                | Op::Resize { path, .. }
                | Op::Run { path, .. }
                | Op::End(path),
            ) => {
                let gone = |p: &Path| !(p == path || matches!(op, Op::End(_)) && p.is_below(path));
                model.tree.retain(|p, _| gone(p));
                if let Some(incoming) = &mut model.incoming {
                    incoming.retain(|p, _| gone(p));
                }
            }
            (Some(Refused::NotRunning), Op::Attach(path)) => {
                if let Some(pane) = model.screens.get_mut(path) {
                    pane.state = PaneState::Saved;
                }
            }
            // Another frontend closed the gone path's tab first.
            (_, Op::Close(_)) if name == mux::Refused::NoTab.name() => {}
            _ => model.error = Some(format!("{} was refused: {name}", label(&op))),
        },
        Reply::Failed(why) => match op {
            Op::Attach(path) => lose(model, Held::Attach(path), Some(&why), fx),
            Op::WatchTree => lose(model, Held::Tree, Some(&why), fx),
            Op::WatchView => lose(model, Held::View, Some(&why), fx),
            _ => model.error = Some(format!("{} failed: {why}", label(&op))),
        },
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
        Held::Attach(_) => None,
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

fn label(op: &Op) -> String {
    match op {
        Op::WatchView => "the view watch".into(),
        Op::WatchTree => "the tree watch".into(),
        Op::Open(p) => format!("open {p}"),
        Op::Close(p) => format!("close {p}"),
        Op::Arrange(p, _) => format!("arrange {p}"),
        Op::Start { path, .. } => format!("start {path}"),
        Op::Run { path, .. } => format!("run {path}"),
        Op::End(p) => format!("end {p}"),
        Op::Send { path, .. } => format!("send to {path}"),
        Op::Resize { path, .. } => format!("resize {path}"),
        Op::Attach(p) => format!("attach {p}"),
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
                model.incoming = Some(BTreeMap::new());
                fx.push(Effect::Call(Op::WatchTree));
            }
            Held::View => fx.push(Effect::Call(Op::WatchView)),
        }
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
    if tabs.is_empty() && !view.is_empty() && model.showing.is_none() {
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
    follow_tree(model, fx);
    if let (Some(new), Some(tab)) = (model.arrived.clone(), model.shown.clone())
        && model.draws(&tab).contains(&new)
        && let Some(placed) = model.placed(&new)
    {
        arrange(model, &tab, Some(placed), fx);
    }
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

    let mut drawn: Vec<Path> = layout.into_iter().map(|(p, _)| p).collect();
    drawn.sort();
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
            let next = old
                .and_then(|old| drawn.iter().find(|p| *p > old))
                .or(drawn.first())
                .cloned();
            match next {
                Some(next) => model.focus.insert(tab, next),
                None => model.focus.remove(&tab),
            };
        }
    }
}
