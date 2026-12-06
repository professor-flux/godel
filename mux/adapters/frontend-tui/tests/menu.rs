//! Right-click menus: what a panel row, a tab, a pane or the empty panel
//! can do, opened where the mouse is, each item doing what its key does.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux_frontend_tui::logic::chrome::{
    PanelLine, Spot, float_frame, menu_rect, menu_rows, panel_rows, spot, tabs,
};
use mux_frontend_tui::logic::menu::{Do, Target, menu_items};
use mux_frontend_tui::{
    Effect, Field, FormKind, Input, Mode, Model, Op, PREFIX, TermSize, start, step,
};
use serde_json::json;
use wire::Path;
use workspaces::{Code, Command, Event, Folder, Kind, Label, Output, Process, Project, Size};

const TERM: TermSize = TermSize {
    rows: 24,
    cols: 100,
};

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn folder() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn key(c: char) -> Input {
    Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn prefix() -> Input {
    Input::Key(PREFIX)
}

fn mouse(button: MouseButton, column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(button),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn right(at: (u16, u16)) -> Input {
    mouse(MouseButton::Right, at.0, at.1)
}

fn left(at: (u16, u16)) -> Input {
    mouse(MouseButton::Left, at.0, at.1)
}

fn release(at: (u16, u16)) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        column: at.0,
        row: at.1,
        modifiers: KeyModifiers::NONE,
    })
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> (Model, Vec<Effect>) {
    let mut all = Vec::new();
    for input in inputs {
        let (next, effects) = step(model, input);
        model = next;
        all.extend(effects);
    }
    (model, all)
}

fn calls(effects: &[Effect]) -> Vec<Op> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Call(op) => Some(op.clone()),
            _ => None,
        })
        .collect()
}

fn process(path: &str, label: &str, kind: Kind) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        command: Command::new("sh"),
        status: workspaces::Status::Running,
        kind,
        folder: folder(),
    }))
}

fn project(path: &str, label: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: folder(),
    }))
}

fn screen(path: &str, text: &str) -> Input {
    let size = Size::new(10, 30).expect("a size");
    Input::Output(p(path), Output::Screen(size, text.as_bytes().to_vec()))
}

/// Projects `dev`, shown, with session `feature-a` and process `sh` side
/// by side, and `research`, with no session; each a tab.
fn world() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let tabs =
        serde_json::from_value(json!({"tabs": [{"path": "/g"}, {"path": "/r"}, {"path": "/"}]}));
    let inputs = vec![
        Input::Viewed(tabs.expect("a view")),
        project("/g", "dev"),
        project("/r", "research"),
        process("/g/fa", "feature-a", Kind::Session),
        process("/g/sh", "sh", Kind::Plain),
        Input::Watched(Event::Live),
        screen("/g/fa", "$ "),
        screen("/g/sh", "$ "),
        // In use from here: each pane is asked its size once.
        Input::Resized(TERM),
    ];
    feed(model, inputs).0
}

/// Where the panel draws the row of `path`.
fn row_at(model: &Model, path: &str) -> (u16, u16) {
    let at = (panel_rows(model).iter())
        .position(|line| matches!(line, PanelLine::Row(row, _) if *row == p(path)))
        .expect("a row shown");
    (6, model.area().row + u16::try_from(at).expect("short"))
}

/// A cell inside the pane of `path`.
fn pane_at(model: &Model, path: &str) -> (u16, u16) {
    let layout = model.layout().expect("a layout");
    let (_, area) = (layout.drawn.iter())
        .find(|(drawn, _)| *drawn == p(path))
        .expect("drawn");
    (area.col + 2, area.row + 2)
}

/// Where the tab line draws the tab of `path`.
fn tab_at(model: &Model, path: &str) -> (u16, u16) {
    let (_, x, _) = (tabs(model).into_iter())
        .find(|(tab, ..)| *tab == p(path))
        .expect("a tab");
    (x + 1, 0)
}

/// The words of the menu open.
fn words(model: &Model) -> Vec<&'static str> {
    let Mode::Menu(menu) = model.mode() else {
        panic!("no menu open: {:?}", model.mode());
    };
    (menu_items(model, &menu.target).into_iter())
        .map(|(_, w)| w)
        .collect()
}

fn target(model: &Model) -> Target {
    match model.mode() {
        Mode::Menu(menu) => menu.target.clone(),
        other => panic!("no menu open: {other:?}"),
    }
}

/// Picks the item of the menu open that says `word`, with a click.
fn pick(model: Model, word: &str) -> (Model, Vec<Effect>) {
    let at = words(&model)
        .iter()
        .position(|w| *w == word)
        .unwrap_or_else(|| panic!("{word} in {:?}", words(&model)));
    let (y, _) = (menu_rows(&model).into_iter())
        .find(|(_, row)| *row == at)
        .expect("drawn");
    let x = menu_rect(&model).x + 2;
    feed(model, [left((x, y))])
}

/// What the user can see change: the mode, the tab shown, the focus, the
/// panel, the zoom, the error and the calls.
fn seen(model: &Model, effects: &[Effect]) -> String {
    let zoom = model.shown().and_then(|tab| model.zoom_of(tab));
    format!(
        "{:?} {:?} {:?} {:?} {zoom:?} {:?} {:?}",
        model.mode(),
        model.shown(),
        model.focus(),
        model.panel(),
        model.error(),
        calls(effects),
    )
}

#[test]
fn right_click_on_a_session_row_offers_open_rename_end() {
    let model = world();
    let at = row_at(&model, "/g/fa");
    let (model, effects) = feed(model, [right(at)]);
    assert_eq!(target(&model), Target::Row(p("/g/fa")));
    assert_eq!(words(&model), ["open", "rename", "end"]);
    assert_eq!(calls(&effects), vec![]);
}

#[test]
fn right_click_on_a_project_row_offers_its_items() {
    let model = world();
    let at = row_at(&model, "/g");
    let (model, _) = feed(model, [right(at)]);
    assert_eq!(target(&model), Target::Row(p("/g")));
    assert_eq!(
        words(&model),
        ["open", "new session here", "fold", "rename", "end"]
    );
    // Folded, it unfolds.
    let (model, _) = feed(world(), [right(at)]);
    let (model, _) = pick(model, "fold");
    let (model, _) = feed(model, [right(at)]);
    assert_eq!(
        words(&model),
        ["open", "new session here", "unfold", "rename", "end"]
    );
}

#[test]
fn right_click_on_a_tab_offers_close_tab_and_rename() {
    let model = world();
    let at = tab_at(&model, "/r");
    let (model, _) = feed(model, [right(at)]);
    assert_eq!(target(&model), Target::Tab(p("/r")));
    assert_eq!(words(&model), ["close tab", "rename"]);
}

#[test]
fn right_click_on_empty_panel_space_offers_new_project() {
    let model = world();
    let at = (4, TERM.rows - 3);
    assert_eq!(spot(&model, at.0, at.1), Spot::PanelSpace);
    let (model, _) = feed(model, [right(at)]);
    assert_eq!(target(&model), Target::Panel);
    assert_eq!(words(&model), ["new project"]);
}

#[test]
fn right_click_on_a_floats_border_opens_its_pane_menu() {
    let model = world();
    let at = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [left(at), release(at)]);
    let (model, _) = feed(model, [prefix(), key('m'), key('f'), code(KeyCode::Esc)]);
    let layout = model.layout().expect("a layout");
    let (_, area) = (layout.drawn.iter())
        .find(|(drawn, _)| *drawn == p("/g/sh"))
        .expect("drawn");
    let (frame, _) = float_frame(&model, area);
    let border = (frame.x, frame.y + 1);
    assert_eq!(spot(&model, border.0, border.1), Spot::Border(p("/g/sh")));
    let (model, _) = feed(model, [right(border)]);
    assert_eq!(target(&model), Target::Pane(p("/g/sh")));
    assert_eq!(words(&model), ["zoom", "tile", "hide", "rename", "end"]);
}

#[test]
fn right_click_in_a_pane_that_does_not_ask_opens_its_menu() {
    let model = world();
    let at = pane_at(&model, "/g/sh");
    let (model, effects) = feed(model, [right(at)]);
    assert_eq!(target(&model), Target::Pane(p("/g/sh")));
    assert_eq!(model.focus(), Some(&p("/g/sh")));
    assert_eq!(words(&model), ["zoom", "float", "hide", "rename", "end"]);
    assert_eq!(calls(&effects), vec![]);
    // A pane stopped offers to run it again.
    let exited = Input::Output(p("/g/sh"), Output::Exited(Code::Exit(1)));
    let (model, _) = feed(world(), [exited, right(at)]);
    assert_eq!(
        words(&model),
        ["zoom", "float", "hide", "run again", "rename", "end"]
    );
}

/// Review focus 3: a right press in a pane whose process asks for the
/// mouse goes to the process, and no menu opens.
#[test]
fn a_right_click_on_a_process_that_asks_goes_to_it() {
    let model = world();
    let at = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [screen("/g/sh", "\x1b[?1000h\x1b[?1006h")]);
    let (model, effects) = feed(model, [right(at)]);
    assert_eq!(model.mode(), &Mode::Work);
    let sent: Vec<_> = (calls(&effects).into_iter())
        .filter(|op| matches!(op, Op::Send { path, .. } if *path == p("/g/sh")))
        .collect();
    assert_eq!(sent.len(), 1, "{effects:?}");
}

/// Each item does what its key does, on what it was opened on.
#[test]
fn each_item_does_what_its_key_does() {
    let model = world();
    let fa = row_at(&model, "/g/fa");
    let dev = row_at(&model, "/g");
    let research = row_at(&model, "/r");
    let sh = pane_at(&model, "/g/sh");
    let row_of = |path: &str| {
        (model.rows().iter())
            .position(|r| *r == p(path))
            .expect("a row")
    };
    // Into the panel, on the tab shown's row, then down to `row`.
    let in_panel = |row: usize| {
        let mut keys = vec![prefix(), key('p')];
        keys.extend((row_of("/g")..row).map(|_| code(KeyCode::Down)));
        keys
    };
    let focused_sh = [left(sh), release(sh)];
    let cases: Vec<(Do, Vec<Input>, &str, Vec<Input>)> = vec![
        (Do::Open, vec![right(fa)], "open", vec![left(fa)]),
        (
            Do::Rename,
            vec![right(fa)],
            "rename",
            [in_panel(row_of("/g/fa")), vec![key('l')]].concat(),
        ),
        (
            Do::Fold,
            vec![right(dev)],
            "fold",
            [in_panel(row_of("/g")), vec![key(' '), code(KeyCode::Esc)]].concat(),
        ),
        (
            Do::End,
            vec![right(fa)],
            "end",
            [in_panel(row_of("/g/fa")), vec![key('e')]].concat(),
        ),
        (
            Do::CloseTab,
            vec![right(tab_at(&model, "/g"))],
            "close tab",
            vec![prefix(), key('c')],
        ),
        (
            Do::Zoom,
            vec![right(sh)],
            "zoom",
            [focused_sh.to_vec(), vec![prefix(), key('z')]].concat(),
        ),
        (
            Do::FloatOrTile,
            vec![right(sh)],
            "float",
            [
                focused_sh.to_vec(),
                vec![prefix(), key('m'), key('f'), code(KeyCode::Esc)],
            ]
            .concat(),
        ),
        (
            Do::Hide,
            vec![right(sh)],
            "hide",
            [
                focused_sh.to_vec(),
                vec![prefix(), key('m'), key('h'), code(KeyCode::Esc)],
            ]
            .concat(),
        ),
        (
            Do::Rename,
            vec![right(sh)],
            "rename",
            [focused_sh.to_vec(), vec![prefix(), key('l')]].concat(),
        ),
        (
            Do::End,
            vec![right(sh)],
            "end",
            [focused_sh.to_vec(), vec![prefix(), key('e')]].concat(),
        ),
        (
            Do::NewProject,
            vec![right((4, TERM.rows - 3))],
            "new project",
            vec![prefix(), key('w')],
        ),
    ];
    for (does, open, word, keys) in cases {
        let (menu, _) = feed(world(), open);
        let (by_menu, menu_effects) = pick(menu, word);
        let (by_keys, key_effects) = feed(world(), keys);
        assert_eq!(
            seen(&by_menu, &menu_effects),
            seen(&by_keys, &key_effects),
            "{does:?}"
        );
    }
    // Run again: on a stopped pane, the run its key asks for.
    let exited = Input::Output(p("/g/sh"), Output::Exited(Code::Exit(1)));
    let (menu, _) = feed(world(), [exited.clone(), right(sh)]);
    let (by_menu, menu_effects) = pick(menu, "run again");
    let keys = [vec![exited], focused_sh.to_vec(), vec![prefix(), key('r')]].concat();
    let (by_keys, key_effects) = feed(world(), keys);
    assert!(
        calls(&key_effects)
            .iter()
            .any(|op| matches!(op, Op::Run { .. }))
    );
    assert_eq!(seen(&by_menu, &menu_effects), seen(&by_keys, &key_effects));
    // A new session here: the form of that project, as its key in its tab.
    let (menu, _) = feed(world(), [right(research)]);
    let (by_menu, _) = pick(menu, "new session here");
    let form = by_menu.form().expect("a form");
    assert_eq!(form.kind, FormKind::Session(p("/r")));
    let (by_keys, _) = feed(world(), [left(tab_at(&model, "/r")), prefix(), key('a')]);
    assert_eq!(by_keys.form(), Some(form));
    // A rename of a tab is its project's.
    let (menu, _) = feed(world(), [right(tab_at(&model, "/r"))]);
    let (by_menu, _) = pick(menu, "rename");
    assert_eq!(
        by_menu.mode(),
        &Mode::Line(Field::Rename(p("/r")), "research".into())
    );
}

#[test]
fn the_menu_opens_at_the_click_and_stays_on_screen() {
    let model = world();
    let at = pane_at(&model, "/g/sh");
    let (opened, _) = feed(model, [right(at)]);
    let rect = menu_rect(&opened);
    assert_eq!((rect.x, rect.y), at);
    let corner = (TERM.cols - 1, TERM.rows - 2);
    let (opened, _) = feed(world(), [right(corner)]);
    let rect = menu_rect(&opened);
    assert!(
        rect.right() <= TERM.cols && rect.bottom() <= TERM.rows,
        "{rect:?}"
    );
    assert!(
        rect.contains(ratatui::layout::Position::new(corner.0, corner.1))
            || rect.right() == TERM.cols
    );
}

#[test]
fn keys_walk_and_run_it_and_esc_or_a_click_outside_closes_it() {
    let model = world();
    let fa = row_at(&model, "/g/fa");
    let (model, _) = feed(model, [right(fa), code(KeyCode::Down)]);
    let Mode::Menu(menu) = model.mode() else {
        panic!("a menu");
    };
    assert_eq!(menu.picked, 1);
    let (model, _) = feed(model, [code(KeyCode::Up), code(KeyCode::Up)]);
    let Mode::Menu(menu) = model.mode() else {
        panic!("a menu");
    };
    assert_eq!(menu.picked, 2, "round the top to the last");
    // Ctrl+Space is no key of it.
    let (model, _) = feed(model, [prefix()]);
    assert!(matches!(model.mode(), Mode::Menu(_)));
    let (model, _) = feed(model, [code(KeyCode::Enter)]);
    assert!(matches!(model.mode(), Mode::Confirm(_)), "end");
    let (model, _) = feed(world(), [right(fa), code(KeyCode::Esc)]);
    assert_eq!(model.mode(), &Mode::Work);
    let (model, _) = feed(world(), [right(fa)]);
    let sh = pane_at(&model, "/g/sh");
    let (model, effects) = feed(model, [left(sh)]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.focus(), Some(&p("/g/fa")), "the click only closes it");
    assert_eq!(calls(&effects), vec![]);
}

#[test]
fn a_right_click_elsewhere_reopens_it_there() {
    let model = world();
    let fa = row_at(&model, "/g/fa");
    let sh = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(fa), right(sh)]);
    assert_eq!(target(&model), Target::Pane(p("/g/sh")));
    assert_eq!((menu_rect(&model).x, menu_rect(&model).y), sh);
}
