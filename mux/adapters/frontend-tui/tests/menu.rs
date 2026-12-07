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
    assert_eq!(
        model.focus(),
        Some(&p("/g/fa")),
        "focused only when an item runs"
    );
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
    assert_eq!(menu.picked, Do::Rename);
    let (model, _) = feed(model, [code(KeyCode::Up), code(KeyCode::Up)]);
    let Mode::Menu(menu) = model.mode() else {
        panic!("a menu");
    };
    assert_eq!(menu.picked, Do::End, "round the top to the last");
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

fn gone(path: &str) -> Input {
    Input::Watched(Event::Ended(p(path)))
}

/// What the menu open says went wrong.
fn menu_error(model: &Model) -> Option<String> {
    match model.mode() {
        Mode::Menu(menu) => menu.error.clone(),
        other => panic!("no menu open: {other:?}"),
    }
}

/// A menu whose target leaves the tree while it is open runs nothing, by
/// Enter or a click, says the target is gone, and focuses no dead pane.
#[test]
fn a_menu_on_a_target_that_goes_does_nothing() {
    let model = world();
    let sh = pane_at(&model, "/g/sh");
    let fa = row_at(&model, "/g/fa");
    let tab = tab_at(&model, "/r");
    let cases: [(Input, &str, &str, &str); 4] = [
        (right(sh), "/g/sh", "end", "sh is gone"),
        (right(sh), "/g/sh", "zoom", "sh is gone"),
        (right(fa), "/g/fa", "rename", "feature-a is gone"),
        (right(tab), "/r", "close tab", "research is gone"),
    ];
    for (open, path, word, said) in cases {
        let opened = || {
            let (model, _) = feed(world(), [open.clone()]);
            let at = words(&model)
                .iter()
                .position(|w| *w == word)
                .expect("an item");
            let walk: Vec<Input> = (0..at).map(|_| code(KeyCode::Down)).collect();
            feed(model, walk).0
        };
        let (model, _) = feed(opened(), [gone(path)]);
        let (by_key, effects) = feed(model, [code(KeyCode::Enter)]);
        assert_eq!(calls(&effects), vec![], "{word}");
        assert_eq!(menu_error(&by_key).as_deref(), Some(said), "{word}");
        assert_ne!(by_key.focus(), Some(&p(path)), "{word}");
        assert_eq!(by_key.shown().and_then(|t| by_key.zoom_of(t)), None);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(TERM.cols, TERM.rows))
                .expect("a terminal");
        terminal
            .draw(|frame| mux_frontend_tui::draw(&by_key, frame))
            .expect("a draw");
        let rect = menu_rect(&by_key);
        let buffer = terminal.backend().buffer();
        let inside: String = (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
            .map(|at| buffer[at].symbol().to_string())
            .collect();
        assert!(inside.contains(said), "{word}: {inside:?}");
        // A click on an item does the same.
        let (model, _) = feed(opened(), [gone(path)]);
        let (y, _) = menu_rows(&model).into_iter().next().expect("an item drawn");
        let x = menu_rect(&model).x + 2;
        let (by_click, effects) = feed(model, [left((x, y))]);
        assert_eq!(calls(&effects), vec![], "{word}");
        assert_eq!(menu_error(&by_click).as_deref(), Some(said), "{word}");
    }
}

/// The item the keys are on is held by what it does: an item that comes
/// above it as the menu changes leaves it lit, and Enter runs it.
#[test]
fn the_menu_pick_is_what_it_does() {
    let model = world();
    let sh = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(sh)]);
    let walk: Vec<Input> = (0..3).map(|_| code(KeyCode::Down)).collect();
    let (model, _) = feed(model, walk);
    let Mode::Menu(menu) = model.mode() else {
        panic!("a menu");
    };
    assert_eq!(menu.picked, Do::Rename);
    let exited = Input::Output(p("/g/sh"), Output::Exited(Code::Exit(1)));
    let (model, _) = feed(model, [exited]);
    assert_eq!(
        words(&model),
        ["zoom", "float", "hide", "run again", "rename", "end"]
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Rename(p("/g/sh")), "sh".into())
    );
}

/// A click lands on the item the frame drew on its row, though the menu
/// changed after that frame and before the click: `rename`, not the
/// `run again` that came in above it.
#[test]
fn a_menu_click_runs_the_item_the_frame_drew() {
    let model = world();
    let sh = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(sh), Input::Drew]);
    let at = words(&model)
        .iter()
        .position(|w| *w == "rename")
        .expect("rename");
    let (y, _) = menu_rows(&model)
        .into_iter()
        .find(|(_, row)| *row == at)
        .expect("rename drawn");
    let x = menu_rect(&model).x + 2;
    let exited = Input::Output(p("/g/sh"), Output::Exited(Code::Exit(1)));
    let (model, _) = feed(model, [exited]);
    assert_eq!(words(&model)[at], "run again", "another item on that row");
    let (model, effects) = feed(model, [left((x, y))]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Rename(p("/g/sh")), "sh".into())
    );
}

/// A pane's menu focuses its pane only when an item runs: Esc, or a click
/// outside, leaves the focus where it was.
#[test]
fn a_pane_menu_focuses_its_pane_only_when_an_item_runs() {
    let model = world();
    assert_eq!(model.focus(), Some(&p("/g/fa")));
    let sh = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(sh), code(KeyCode::Esc)]);
    assert_eq!(model.focus(), Some(&p("/g/fa")));
    let fa = pane_at(&model, "/g/fa");
    let (model, _) = feed(model, [right(sh), left(fa)]);
    assert_eq!(model.focus(), Some(&p("/g/fa")));
    let (model, _) = feed(model, [right(sh)]);
    let (model, _) = pick(model, "zoom");
    assert_eq!(model.focus(), Some(&p("/g/sh")));
    assert_eq!(model.zoom_of(&p("/g")), Some(&p("/g/sh")));
}

/// A right press outside a palette or the keys sheet closes it and opens
/// the menu of what it lands on.
#[test]
fn a_right_press_outside_a_palette_or_the_sheet_opens_a_menu_there() {
    let model = world();
    let fa = row_at(&model, "/g/fa");
    let (model, _) = feed(model, [prefix(), key(' ')]);
    assert!(model.palette().is_some());
    let (model, _) = feed(model, [right(fa)]);
    assert_eq!(target(&model), Target::Row(p("/g/fa")));
    let tab = tab_at(&world(), "/r");
    let (model, _) = feed(world(), [prefix(), key('?'), right(tab)]);
    assert_eq!(target(&model), Target::Tab(p("/r")));
}

/// A right click after the prefix, or in the panel, opens a menu too.
#[test]
fn a_right_click_after_the_prefix_or_in_the_panel_opens_a_menu() {
    let fa = row_at(&world(), "/g/fa");
    let (model, _) = feed(world(), [prefix(), right(fa)]);
    assert_eq!(target(&model), Target::Row(p("/g/fa")));
    let (model, _) = feed(world(), [prefix(), key('p'), right(fa)]);
    assert_eq!(target(&model), Target::Row(p("/g/fa")));
}

/// `/`'s row only opens, and the tab of `/` only closes.
#[test]
fn the_roots_row_only_opens_and_its_tab_only_closes() {
    let model = world();
    let root = row_at(&model, "/");
    let (model, _) = feed(model, [right(root)]);
    assert_eq!(target(&model), Target::Row(Path::root()));
    assert_eq!(words(&model), ["open"]);
    let tab = tab_at(&world(), "/");
    let (model, _) = feed(world(), [right(tab)]);
    assert_eq!(target(&model), Target::Tab(Path::root()));
    assert_eq!(words(&model), ["close tab"]);
}

/// A process's row offers what a session's does; a session's row with
/// rows under it also folds.
#[test]
fn a_process_row_and_a_session_row_with_rows_under_it() {
    let model = world();
    let sh = row_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(sh)]);
    assert_eq!(target(&model), Target::Row(p("/g/sh")));
    assert_eq!(words(&model), ["open", "rename", "end"]);
    let (model, _) = feed(world(), [process("/g/fa/x", "x", Kind::Plain)]);
    let fa = row_at(&model, "/g/fa");
    let (model, _) = feed(model, [right(fa)]);
    assert_eq!(words(&model), ["open", "fold", "rename", "end"]);
}

/// A zoomed pane's menu unzooms it.
#[test]
fn a_zoomed_panes_menu_unzooms_it() {
    let model = world();
    let sh = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(sh)]);
    let (model, _) = pick(model, "zoom");
    assert_eq!(model.zoom_of(&p("/g")), Some(&p("/g/sh")));
    let at = pane_at(&model, "/g/sh");
    let (model, _) = feed(model, [right(at)]);
    assert_eq!(words(&model)[0], "unzoom");
    let (model, _) = pick(model, "unzoom");
    assert_eq!(model.zoom_of(&p("/g")), None);
    assert_eq!(model.focus(), Some(&p("/g/sh")));
}
