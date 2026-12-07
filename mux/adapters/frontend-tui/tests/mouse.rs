//! The mouse, the menu's arrows, Alt and the arrows, and the lines between
//! panes: everything the user can reach without remembering a key.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux::View;
use mux_frontend_tui::logic::chrome::{
    COMMANDS, Press, Spot, command_of, foot, guide_items, palette_rect, spot, tabs,
};
use mux_frontend_tui::{
    Effect, Field, FormField, Input, Mode, Model, Op, PREFIX, Reply, TermSize, draw, encode_mouse,
    start, step,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::style::{Color, Modifier};
use vt100::{MouseProtocolEncoding, MouseProtocolMode};
use wire::Path;
use workspaces::{Code, Command, Event, Folder, Kind, Label, Output, Process, Size, Status};

const ROWS: u16 = 24;
const COLS: u16 = 100;
/// The first column and row of the tab, past the panel and the tab line.
const LEFT: u16 = 24;
const TOP: u16 = 1;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn folder() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn process(path: &str, kind: Kind) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: label_of(&p(path)),
        command: Command::new("sh"),
        status: Status::Running,
        kind,
        folder: folder(),
    }))
}

/// The project at `path`, labelled by its last segment.
fn project_at(path: &str) -> Input {
    Input::Watched(Event::Project(workspaces::Project {
        path: p(path),
        label: label_of(&p(path)),
        folder: folder(),
    }))
}

fn viewed(tabs: &[&str]) -> Input {
    let json = serde_json::json!({
        "tabs": tabs.iter().map(|t| serde_json::json!({"path": t})).collect::<Vec<_>>()
    });
    Input::Viewed(serde_json::from_value::<View>(json).expect("a view"))
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> Model {
    for input in inputs {
        model = step(model, input).0;
    }
    model
}

/// `/a` and `/b` side by side in tab `/`, with `/s`, a project, in the view.
fn two_panes() -> Model {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    feed(
        model,
        [
            viewed(&["/", "/s"]),
            process("/a", Kind::Plain),
            process("/b", Kind::Plain),
            project_at("/s"),
            Input::Watched(Event::Live),
        ],
    )
}

fn screen(path: &str, text: &str) -> Input {
    let size = Size::new(22, 37).expect("a size in bounds");
    Input::Output(p(path), Output::Screen(size, text.as_bytes().to_vec()))
}

fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn press(column: u16, row: u16) -> Input {
    mouse(MouseEventKind::Down(MouseButton::Left), column, row)
}

fn release(column: u16, row: u16) -> Input {
    mouse(MouseEventKind::Up(MouseButton::Left), column, row)
}

fn dragged(column: u16, row: u16) -> Input {
    mouse(MouseEventKind::Drag(MouseButton::Left), column, row)
}

fn alt(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::ALT))
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn letter(c: char) -> Input {
    code(KeyCode::Char(c))
}

fn sent(effects: &[Effect]) -> Vec<(Path, Vec<u8>)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Call(Op::Send { path, bytes }) => Some((path.clone(), bytes.clone())),
            _ => None,
        })
        .collect()
}

fn buffer(model: &Model) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(COLS, ROWS)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

fn symbol(buffer: &Buffer, x: u16, y: u16) -> String {
    buffer[(x, y)].symbol().to_string()
}

fn column_of(model: &Model, label: &str) -> u16 {
    let item = foot(model, COLS)
        .into_iter()
        .find(|p| p.item.key == label)
        .expect("the item is at the foot");
    item.x + 1
}

/// A view of `cols` columns with tab `/`, a wide-named project and `/s`.
fn wide_tabs(cols: u16) -> Model {
    let size = TermSize { rows: ROWS, cols };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    feed(
        model,
        [
            viewed(&["/", "/\u{65e5}\u{672c}\u{8a9e}", "/s"]),
            process("/a", Kind::Plain),
            project_at("/\u{65e5}\u{672c}\u{8a9e}"),
            project_at("/s"),
            Input::Watched(Event::Live),
        ],
    )
}

/// From `wide_tabs`, the keys to the form of a new session in the
/// wide-named project.
fn agent_step() -> Vec<Input> {
    vec![
        Input::Key(PREFIX),
        letter('t'),
        Input::Key(PREFIX),
        letter('a'),
    ]
}

fn buffer_of(model: &Model, cols: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(cols, ROWS)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

#[test]
fn every_foot_item_is_pressed_where_it_is_drawn() {
    let error = || Input::Answer(Op::Close(p("/")), Reply::Failed("x".repeat(30)));
    let modes = [
        vec![],
        vec![error()],
        vec![Input::Key(PREFIX)],
        vec![error(), Input::Key(PREFIX)],
        vec![Input::Key(PREFIX), letter('p')],
        vec![Input::Key(PREFIX), letter('m')],
        vec![error(), Input::Key(PREFIX), letter('m')],
        vec![Input::Key(PREFIX), letter('s')],
        vec![Input::Key(PREFIX), letter('e')],
        agent_step(),
    ];
    for cols in 1..=130 {
        for inputs in &modes {
            let model = feed(wide_tabs(cols), inputs.clone());
            let drawn = buffer_of(&model, cols);
            for placed in foot(&model, cols) {
                let at = placed.x + 1;
                if at >= cols {
                    continue;
                }
                let first = placed.item.key.chars().next().expect("a label").to_string();
                assert_eq!(symbol(&drawn, at, ROWS - 1), first, "{cols}: {placed:?}");
                let answer = spot(&model, at, ROWS - 1);
                assert_eq!(answer, Spot::Foot(placed.item.press), "{cols}: {placed:?}");
            }
            for (tab, x, _) in tabs(&model) {
                let at = x + 1;
                let answer = spot(&model, at, 0);
                if at >= cols || answer == Spot::Nothing {
                    continue;
                }
                let label = model.label_of(&tab).to_string();
                let first = label.chars().next().expect("a name").to_string();
                // A wide first character the edge cuts is drawn blank.
                let wide = ratatui::text::Line::from(first.as_str()).width();
                if usize::from(at) + wide > usize::from(cols) {
                    continue;
                }
                assert_eq!(symbol(&drawn, at, 0), first, "{cols}: {tab}");
                assert_eq!(answer, Spot::Tab(tab), "{cols}");
            }
        }
    }
}

/// On a terminal too short for the key guide, the menu's keys are at the
/// foot, and the one the arrows are on is lit there.
#[test]
fn the_menu_item_the_arrows_are_on_shows_when_its_words_gave_way() {
    const ROWS: u16 = 9;
    let size = TermSize {
        rows: ROWS,
        cols: 80,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let model = feed(model, [Input::Watched(Event::Live), Input::Key(PREFIX)]);
    let model = feed(model, [code(KeyCode::Left)]);
    let placed = foot(&model, 80);
    let at = |key: &str| {
        let item = placed.iter().find(|p| p.item.key == key).expect("placed");
        assert!(!item.worded, "{item:?}");
        item.x + 1
    };
    let mut terminal = Terminal::new(TestBackend::new(80, ROWS)).expect("a terminal");
    terminal.draw(|frame| draw(&model, frame)).expect("a draw");
    let drawn = terminal.backend().buffer();
    assert_eq!(
        drawn[(at("q"), ROWS - 1)].bg,
        Color::Cyan,
        "the arrows are on q"
    );
    assert_eq!(drawn[(at("r"), ROWS - 1)].bg, Color::DarkGray);
}

#[test]
fn a_long_tab_line_does_not_overflow() {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let names: Vec<String> = (0..3)
        .map(|n| format!("/{}{n}", "x".repeat(25_000)))
        .collect();
    let tabs_named: Vec<&str> = names.iter().map(String::as_str).collect();
    // Before the tree is read, a tab is named by its path's last segment.
    let model = feed(model, [viewed(&tabs_named)]);
    assert_eq!(tabs(&model).len(), 3);
    assert_eq!(spot(&model, COLS - 1, 0), Spot::Tab(p(&names[0])));
}

#[test]
fn a_foot_button_does_what_its_key_does() {
    let at = column_of(&two_panes(), "Space");
    let model = feed(two_panes(), [press(at, ROWS - 1)]);
    assert!(model.palette().is_some(), "the button opens go to");
    let at = column_of(&two_panes(), "Ctrl+Space");
    let model = feed(two_panes(), [press(at, ROWS - 1)]);
    assert_eq!(*model.mode(), Mode::Prefix);
    let at = column_of(&model, "Esc");
    let model = feed(model, [press(at, ROWS - 1)]);
    assert_eq!(*model.mode(), Mode::Work);
}

#[test]
fn the_spare_keys_of_a_narrow_foot_give_way_and_its_menu_stays() {
    let size = TermSize { rows: 24, cols: 30 };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let placed = foot(&model, 30);
    assert!(placed.iter().any(|p| p.item.key == "Ctrl+Space"));
    assert!(placed.iter().all(|p| p.x + p.width <= 30), "{placed:?}");
    assert!(!placed.iter().any(|p| p.item.key == "q"), "{placed:?}");
}

#[test]
fn a_click_on_a_tab_shows_it() {
    // ` main ` takes columns 0 to 5, ` / ` starts at 7 and ` /s ` at 11.
    let model = feed(two_panes(), [press(12, 0)]);
    assert_eq!(model.shown(), Some(&p("/s")));
    let model = feed(model, [press(8, 0)]);
    assert_eq!(model.shown(), Some(&p("/")));
    let model = feed(model, [press(10, 0)]);
    assert_eq!(model.shown(), Some(&p("/")), "the blank is no tab");
}

#[test]
fn a_click_on_a_pane_gives_it_focus_and_reaches_no_process_that_did_not_ask() {
    let (model, effects) = step(two_panes(), press(90, 5));
    assert_eq!(model.focus(), Some(&p("/b")));
    assert!(sent(&effects).is_empty());
    let model = feed(model, [release(90, 5), press(LEFT + 1, 5)]);
    assert_eq!(model.focus(), Some(&p("/a")));
}

#[test]
fn a_click_on_a_panel_row_focuses_opens_or_folds() {
    // Rows: `/` 1, `a` 2, `b` 3, the project `s` 4 and its session `k` 5.
    let model = feed(two_panes(), [process("/s/k", Kind::Session)]);
    let model = feed(model, [press(8, 3)]);
    assert_eq!(model.focus(), Some(&p("/b")), "a drawn process takes focus");
    let (model, effects) = step(model, press(8, 5));
    assert_eq!(model.shown(), Some(&p("/s")), "a session shows its project");
    assert_eq!(model.focus(), Some(&p("/s/k")));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::Call(Op::Open(_))))
    );
    let model = feed(model, [press(8, 2)]);
    assert_eq!(
        model.shown(),
        Some(&Path::root()),
        "a process shows its home tab"
    );
    assert_eq!(model.focus(), Some(&p("/a")));
    let model = feed(model, [press(0, 1)]);
    assert_eq!(
        model.rows(),
        vec![p("/"), p("/s"), p("/s/k")],
        "the mark folds"
    );
    let model = feed(model, [press(0, 1)]);
    assert_eq!(model.rows().len(), 5, "and unfolds");
}

#[test]
fn a_click_lands_on_the_row_drawn_when_the_panel_has_scrolled() {
    let size = TermSize { rows: 6, cols: 80 };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let mut inputs = vec![viewed(&["/", "/s"])];
    inputs.extend((0..6).map(|n| process(&format!("/a{n}"), Kind::Plain)));
    inputs.push(project_at("/s"));
    inputs.push(Input::Watched(Event::Live));
    inputs.push(press(12, 0));
    let model = feed(model, inputs);
    assert_eq!(model.shown(), Some(&p("/s")));
    // Eight rows in four lines: `/a3`, `/a4`, `/a5` and `/s`, the marked one.
    let model = feed(model, [press(8, 4)]);
    assert_eq!(model.panel().selected, 7);
    let model = feed(model, [press(8, 1)]);
    assert_eq!(model.panel().selected, 4, "the fifth row of all");
}

#[test]
fn a_line_or_a_confirmation_takes_only_the_foot() {
    let model = feed(two_panes(), [Input::Key(PREFIX), code(KeyCode::Char('s'))]);
    let waiting = model.mode().clone();
    let model = feed(model, [press(90, 5), press(12, 0), press(8, 3)]);
    assert_eq!(*model.mode(), waiting);
    assert_eq!(model.focus(), Some(&p("/a")));
    let at = column_of(&model, "Esc");
    let model = feed(model, [press(at, ROWS - 1)]);
    assert_eq!(*model.mode(), Mode::Work);
}

#[test]
fn the_mouse_reaches_a_process_that_asked_at_its_own_cell() {
    let model = feed(two_panes(), [screen("/b", "\x1b[?1002h\x1b[?1006h")]);
    let b = model.layout().expect("a layout").drawn[1].1;
    let (model, effects) = step(model, press(b.col + 2, b.row + 1));
    assert_eq!(sent(&effects), vec![(p("/b"), b"\x1b[<0;3;2M".to_vec())]);
    // A drag out of the pane stays with it, at its edge.
    let (model, effects) = step(model, dragged(0, b.row + 1));
    assert_eq!(sent(&effects), vec![(p("/b"), b"\x1b[<32;1;2M".to_vec())]);
    let (model, effects) = step(model, release(0, b.row + 1));
    assert_eq!(sent(&effects), vec![(p("/b"), b"\x1b[<0;1;2m".to_vec())]);
    assert!(model.selection().is_none());
    let (_, effects) = step(model, dragged(b.col + 2, b.row + 1));
    assert!(sent(&effects).is_empty(), "nothing is held now");
}

#[test]
fn a_mouse_report_keeps_to_what_the_process_asked_for() {
    let press = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::CONTROL,
    };
    let up = MouseEvent {
        kind: MouseEventKind::Up(MouseButton::Left),
        ..press
    };
    let drag = MouseEvent {
        kind: MouseEventKind::Drag(MouseButton::Left),
        ..press
    };
    let (sgr, plain) = (MouseProtocolEncoding::Sgr, MouseProtocolEncoding::Default);
    let at = (1, 2);
    let pressing = MouseProtocolMode::PressRelease;
    let report = encode_mouse(&press, at, pressing, sgr);
    assert_eq!(report, Some(b"\x1b[<16;3;2M".to_vec()));
    assert_eq!(encode_mouse(&press, at, MouseProtocolMode::None, sgr), None);
    assert_eq!(encode_mouse(&up, at, MouseProtocolMode::Press, sgr), None);
    assert_eq!(encode_mouse(&drag, at, pressing, sgr), None);
    let old = encode_mouse(&press, at, pressing, plain);
    assert_eq!(old, Some(vec![0x1b, b'[', b'M', 48, 35, 34]));
    let old_up = encode_mouse(&up, at, pressing, plain);
    assert_eq!(old_up, Some(vec![0x1b, b'[', b'M', 51, 35, 34]));
    let far = encode_mouse(&press, (1, 300), pressing, plain);
    assert_eq!(far, None, "the old form cannot say column 301");
}

#[test]
fn a_drag_selects_and_a_release_copies() {
    let model = feed(two_panes(), [screen("/a", "hello world\r\nnext line")]);
    let start = LEFT;
    let model = feed(model, [press(start + 6, TOP)]);
    let model = feed(model, [dragged(start + 3, TOP + 1)]);
    let (model, effects) = step(model, release(start + 3, TOP + 1));
    assert!(
        effects.contains(&Effect::Copy("world\nnext".into())),
        "{effects:?}"
    );
    let drawn = buffer(&model);
    let held = &drawn[(start + 7, TOP)];
    assert!(held.modifier.contains(Modifier::REVERSED), "{held:?}");
    let before = &drawn[(start + 5, TOP)];
    assert!(!before.modifier.contains(Modifier::REVERSED), "{before:?}");
    let model = feed(model, [code(KeyCode::Char('x'))]);
    assert!(model.selection().is_none(), "a key clears it");
}

/// Another button pressed during a drag leaves the drag to finish, and its
/// release copies.
#[test]
fn another_button_during_a_drag_keeps_the_selection() {
    let model = feed(two_panes(), [screen("/a", "hello world")]);
    let other = mouse(MouseEventKind::Down(MouseButton::Right), LEFT + 2, TOP);
    let other_up = mouse(MouseEventKind::Up(MouseButton::Right), LEFT + 2, TOP);
    let model = feed(
        model,
        [press(LEFT, TOP), dragged(LEFT + 4, TOP), other, other_up],
    );
    let (_, effects) = step(model, release(LEFT + 4, TOP));
    assert!(
        effects.contains(&Effect::Copy("hello".into())),
        "{effects:?}"
    );
}

#[test]
fn a_click_copies_nothing() {
    let model = feed(two_panes(), [screen("/a", "hello"), press(LEFT, TOP)]);
    let (model, effects) = step(model, release(LEFT, TOP));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Copy(_))));
    assert!(model.selection().is_none());
}

#[test]
fn the_wheel_reads_a_panes_history_and_a_key_comes_back() {
    let lines: String = (0..40).map(|n| format!("line {n}\r\n")).collect();
    let model = feed(two_panes(), [screen("/a", &lines)]);
    let up = mouse(MouseEventKind::ScrollUp, LEFT + 1, TOP + 1);
    let (model, effects) = step(model, up);
    assert!(sent(&effects).is_empty(), "the history is the pane's own");
    let top = |model: &Model| {
        model
            .pane(&p("/a"))
            .expect("a pane")
            .parser
            .screen()
            .scrollback()
    };
    assert_eq!(top(&model), 3);
    let drawn = buffer(&model);
    let mark: String = (LEFT..LEFT + 37).map(|x| symbol(&drawn, x, TOP)).collect();
    assert!(mark.contains("3 rows back"), "{mark}");
    let (model, effects) = step(model, code(KeyCode::Char('x')));
    assert_eq!(top(&model), 0);
    assert_eq!(sent(&effects).len(), 1);
}

#[test]
fn the_wheel_on_a_full_screen_program_sends_arrows() {
    let model = feed(two_panes(), [screen("/b", "\x1b[?1049h")]);
    let b = model.layout().expect("a layout").drawn[1].1;
    let (_, effects) = step(model, mouse(MouseEventKind::ScrollDown, b.col, b.row));
    assert_eq!(
        sent(&effects),
        vec![(p("/b"), b"\x1b[B\x1b[B\x1b[B".to_vec())]
    );
}

#[test]
fn the_wheel_reaches_a_process_that_asked() {
    let model = feed(two_panes(), [screen("/a", "\x1b[?1000h\x1b[?1006h")]);
    let up = mouse(MouseEventKind::ScrollUp, LEFT, TOP);
    let (_, effects) = step(model, up);
    assert_eq!(sent(&effects), vec![(p("/a"), b"\x1b[<64;1;1M".to_vec())]);
}

#[test]
fn the_arrows_walk_the_menu_and_enter_does_its_item() {
    let model = feed(
        two_panes(),
        [
            Input::Key(PREFIX),
            code(KeyCode::Right),
            code(KeyCode::Right),
            code(KeyCode::Right),
            code(KeyCode::Left),
        ],
    );
    assert_eq!(*model.mode(), Mode::Prefix);
    assert_eq!(model.menu(), 2);
    assert_eq!(COMMANDS[2].key, 's');
    let drawn = buffer(&model);
    let cell = |key: char| {
        let (cell, _) = (guide_items(&model).into_iter())
            .find(|(_, k)| *k == key)
            .expect("on the guide");
        &drawn[(cell.x + 2, cell.y)]
    };
    assert!(cell('s').modifier.contains(Modifier::REVERSED), "lit");
    assert!(!cell('w').modifier.contains(Modifier::REVERSED));
    let model = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(
        *model.mode(),
        Mode::Line(Field::Process(p("/")), String::new())
    );
}

#[test]
fn alt_and_an_arrow_move_focus_and_reach_no_process() {
    let (model, effects) = step(two_panes(), alt(KeyCode::Right));
    assert_eq!(model.focus(), Some(&p("/b")));
    assert!(sent(&effects).is_empty());
    let model = feed(model, [alt(KeyCode::Right)]);
    assert_eq!(model.focus(), Some(&p("/b")), "nothing lies further");
    let model = feed(model, [alt(KeyCode::Left)]);
    assert_eq!(model.focus(), Some(&p("/a")));
    let model = feed(model, [alt(KeyCode::Left)]);
    assert_eq!(
        *model.mode(),
        Mode::InPanel,
        "left of the panes is the panel"
    );
}

#[test]
fn the_arrows_fold_a_panel_row_and_right_leaves() {
    let model = feed(two_panes(), [Input::Key(PREFIX), code(KeyCode::Char('p'))]);
    assert_eq!(model.panel().selected, 0);
    let model = feed(model, [code(KeyCode::Left)]);
    assert_eq!(model.rows(), vec![p("/"), p("/s")]);
    let model = feed(model, [code(KeyCode::Right)]);
    assert_eq!(model.rows().len(), 4);
    assert_eq!(*model.mode(), Mode::InPanel, "unfolding stays");
    let model = feed(model, [code(KeyCode::Right)]);
    assert_eq!(*model.mode(), Mode::Work);
}

#[test]
fn a_line_runs_between_panes_and_takes_no_cell_of_theirs() {
    let model = feed(two_panes(), [screen("/a", "x")]);
    let layout = model.layout().expect("a layout");
    let (a, b) = (layout.drawn[0].1, layout.drawn[1].1);
    let line = a.col + a.cols.get();
    assert_eq!(line + 1, b.col, "one column between them");
    let drawn = buffer(&model);
    for y in TOP..ROWS - 1 {
        assert_eq!(symbol(&drawn, line, y), "\u{2502}", "row {y}");
    }
}

#[test]
fn the_lines_join_and_light_along_the_pane_in_focus() {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    // The default rule: the seat `/p/s` at the left, two stacked at its right.
    let model = feed(
        model,
        [
            viewed(&["/p"]),
            project_at("/p"),
            process("/p/s", Kind::Session),
            process("/p/s/one", Kind::Plain),
            process("/p/s/two", Kind::Plain),
            Input::Watched(Event::Live),
        ],
    );
    assert_eq!(model.focus(), Some(&p("/p/s")));
    let layout = model.layout().expect("a layout");
    let right = layout.drawn[1].1;
    let line = right.col - 1;
    let across = right.row + right.rows.get();
    let drawn = buffer(&model);
    assert_eq!(
        symbol(&drawn, line, across),
        "\u{251c}",
        "a tee where they meet"
    );
    assert_eq!(symbol(&drawn, line + 1, across), "\u{2500}");
    assert_eq!(drawn[(line, TOP)].fg, Color::Cyan, "along the focus");
    assert_eq!(drawn[(line + 1, across)].fg, Color::DarkGray);
    let model = feed(model, [press(right.col, right.row)]);
    let drawn = buffer(&model);
    assert_eq!(drawn[(line + 1, across)].fg, Color::Cyan);
}

#[test]
fn the_cursor_shows_only_where_keys_go() {
    let cursor = |model: &Model| {
        let mut terminal = Terminal::new(TestBackend::new(COLS, ROWS)).expect("a terminal");
        terminal.hide_cursor().expect("hidden");
        terminal.draw(|frame| draw(model, frame)).expect("a draw");
        (
            terminal.backend().cursor_visible(),
            terminal.get_cursor_position().expect("a cursor"),
        )
    };
    let work = feed(two_panes(), [screen("/a", "x")]);
    assert_eq!(cursor(&work), (true, Position::new(LEFT + 1, TOP)));
    let panel = feed(work, [Input::Key(PREFIX), code(KeyCode::Char('p'))]);
    assert!(!cursor(&panel).0);
    let arrange = feed(
        two_panes(),
        [
            screen("/a", "x"),
            Input::Key(PREFIX),
            code(KeyCode::Char('m')),
        ],
    );
    assert_eq!(*arrange.mode(), Mode::Arrange);
    assert!(!cursor(&arrange).0);
    let resize = feed(arrange, [code(KeyCode::Char('r'))]);
    assert_eq!(*resize.mode(), Mode::Resize);
    assert!(!cursor(&resize).0);
    let go_to = feed(
        two_panes(),
        [
            screen("/a", "x"),
            Input::Key(PREFIX),
            code(KeyCode::Char(' ')),
            code(KeyCode::Char('x')),
            code(KeyCode::Char('y')),
        ],
    );
    let filter = palette_rect(&go_to);
    let end = Position::new(filter.x + 2 + 2, filter.y + 1);
    assert_eq!(cursor(&go_to), (true, end), "at the end of the filter");
    let sheet = feed(
        two_panes(),
        [
            screen("/a", "x"),
            Input::Key(PREFIX),
            code(KeyCode::Char('?')),
        ],
    );
    assert!(!cursor(&sheet).0, "none in the sheet");
    let menu = feed(
        two_panes(),
        [
            screen("/a", "x"),
            Input::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Right),
                column: LEFT + 1,
                row: TOP,
                modifiers: KeyModifiers::NONE,
            }),
        ],
    );
    assert!(
        menu.menu_open().is_some(),
        "a right click opens the pane's menu"
    );
    assert!(!cursor(&menu).0, "none in a menu");
}

/// The form's foot names its keys, each pressed as the key: Tab moves to
/// the next field, Esc cancels, and Enter starts the agent picked.
#[test]
fn the_form_is_pressed_at_the_foot() {
    let form = |model: &Model| model.form().cloned().expect("a form");
    let foot_row = |model: &Model| {
        let drawn = buffer(model);
        (0..COLS)
            .map(|x| symbol(&drawn, x, ROWS - 1))
            .collect::<String>()
    };
    let model = feed(wide_tabs(COLS), agent_step());
    assert_eq!(form(&model).at, FormField::Agent);
    let shown = foot_row(&model);
    for words in ["Enter  start", "Tab  next field", "Esc  cancel"] {
        assert!(shown.contains(words), "{words:?} in {shown:?}");
    }
    let at = column_of(&model, "Tab");
    let (model, effects) = step(model, press(at, ROWS - 1));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Call(_))));
    assert_eq!(form(&model).at, FormField::Folder);

    let at = column_of(&model, "Esc");
    let (cancelled, effects) = step(model, press(at, ROWS - 1));
    assert_eq!(cancelled.mode(), &Mode::Work);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Call(_))));

    let mut keys = agent_step();
    keys.push(code(KeyCode::Right));
    let model = feed(wide_tabs(COLS), keys);
    let at = column_of(&model, "Enter");
    let (model, effects) = step(model, press(at, ROWS - 1));
    let command = effects.into_iter().find_map(|e| match e {
        Effect::Call(Op::Start { command, .. }) => Some(command),
        _ => None,
    });
    assert_eq!(command, Some(Command::new("godel").arg("bridge").arg("pi")));
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn the_oldest_reports_carry_no_modifier_and_no_wheel() {
    let press = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: 0,
        modifiers: KeyModifiers::CONTROL,
    };
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        ..press
    };
    let (mode, sgr) = (MouseProtocolMode::Press, MouseProtocolEncoding::Sgr);
    let report = encode_mouse(&press, (0, 0), mode, sgr);
    assert_eq!(report, Some(b"\x1b[<0;1;1M".to_vec()));
    assert_eq!(encode_mouse(&wheel, (0, 0), mode, sgr), None);
}

#[test]
fn a_click_with_an_error_showing_lands_on_what_is_drawn() {
    let error = Input::Answer(Op::Close(p("/")), Reply::Failed("x".repeat(60)));
    let model = feed(two_panes(), [error]);
    let at = column_of(&model, "Ctrl+Space") + 12;
    let (model, effects) = step(model, press(at, ROWS - 1));
    assert!(!effects.contains(&Effect::Exit(None)), "{effects:?}");
    assert_eq!(
        *model.mode(),
        Mode::Prefix,
        "the word drawn there is menu's"
    );
}

#[test]
fn another_button_keeps_its_release() {
    let model = feed(two_panes(), [screen("/a", "\x1b[?1002h\x1b[?1006h")]);
    let right = MouseEventKind::Down(MouseButton::Right);
    let model = feed(model, [mouse(right, LEFT, TOP)]);
    let (_, effects) = step(model, mouse(MouseEventKind::Up(MouseButton::Right), 0, TOP));
    assert_eq!(sent(&effects), vec![(p("/a"), b"\x1b[<2;1;1m".to_vec())]);
}

/// Another button's release leaves the process holding the left's drag.
#[test]
fn a_process_keeps_its_drag_through_another_buttons_release() {
    let model = feed(two_panes(), [screen("/a", "\x1b[?1002h\x1b[?1006h")]);
    let right = |kind| mouse(kind, LEFT, TOP);
    let model = feed(
        model,
        [
            press(LEFT, TOP),
            right(MouseEventKind::Down(MouseButton::Right)),
            right(MouseEventKind::Up(MouseButton::Right)),
        ],
    );
    let (_, effects) = step(model, release(LEFT + 1, TOP));
    assert_eq!(sent(&effects), vec![(p("/a"), b"\x1b[<0;2;1m".to_vec())]);
}

#[test]
fn a_selection_stays_on_a_screen_smaller_than_its_pane() {
    let size = Size::new(5, 10).expect("a size in bounds");
    let small = Input::Output(p("/a"), Output::Screen(size, b"hi".to_vec()));
    let exited = Input::Output(p("/a"), Output::Exited(Code::Exit(0)));
    let model = feed(two_panes(), [small, exited, press(LEFT + 20, TOP + 1)]);
    let model = feed(model, [dragged(LEFT + 20, TOP + 4)]);
    let (model, _) = step(model, release(LEFT + 20, TOP + 4));
    let selection = model.selection().expect("a selection");
    assert_eq!(selection.from.1, 9, "the screen's last column");
    // Exited, so the screen starts on the pane's second row.
    let drawn = buffer(&model);
    let held = &drawn[(LEFT + 5, TOP + 2)];
    assert!(held.modifier.contains(Modifier::REVERSED), "{held:?}");
    let outside = &drawn[(LEFT + 20, TOP + 2)];
    assert!(
        !outside.modifier.contains(Modifier::REVERSED),
        "{outside:?}"
    );
}

#[test]
fn a_drag_over_blanks_copies_nothing() {
    let model = feed(two_panes(), [screen("/a", ""), press(LEFT + 5, TOP + 3)]);
    let model = feed(model, [dragged(LEFT + 9, TOP + 4)]);
    let (_, effects) = step(model, release(LEFT + 9, TOP + 4));
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Copy(_))),
        "{effects:?}"
    );
}

#[test]
fn a_waiting_confirmation_keeps_the_mouse_from_processes() {
    let model = feed(
        two_panes(),
        [
            screen("/a", "\x1b[?1049h"),
            Input::Key(PREFIX),
            code(KeyCode::Char('e')),
        ],
    );
    let (model, effects) = step(model, mouse(MouseEventKind::ScrollUp, LEFT, TOP));
    assert!(sent(&effects).is_empty(), "{effects:?}");
    let right = MouseEventKind::Down(MouseButton::Right);
    let (_, effects) = step(model, mouse(right, LEFT, TOP));
    assert!(sent(&effects).is_empty(), "{effects:?}");
}

#[test]
fn the_foot_answers_on_a_terminal_of_two_rows() {
    let size = TermSize {
        rows: 2,
        cols: COLS,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let at = column_of(&model, "Ctrl+Space");
    let model = feed(model, [press(at, 1)]);
    assert_eq!(*model.mode(), Mode::Prefix);
}

#[test]
fn the_not_shown_note_is_no_tab() {
    let size = TermSize { rows: 24, cols: 30 };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    let mut inputs = vec![viewed(&["/", "/a-long-session-name"])];
    inputs.push(project_at("/a-long-session-name"));
    inputs.extend((0..6).map(|n| process(&format!("/a{n}"), Kind::Plain)));
    inputs.extend([
        Input::Watched(Event::Live),
        Input::Key(PREFIX),
        code(KeyCode::Char('f')),
    ]);
    let model = feed(model, inputs);
    assert!(model.layout().expect("a layout").left > 0);
    assert_eq!(model.shown(), Some(&p("/")));

    assert_eq!(spot(&model, 20, 0), Spot::Nothing);
    assert_eq!(spot(&model, 14, 0), Spot::Tab(p("/a-long-session-name")));
}

#[test]
fn a_press_on_a_floats_border_focuses_it_and_selects_nothing() {
    let json = serde_json::json!({ "tabs": [{ "path": "/", "arrangement": {
        "tiled": { "Pane": "/a" },
        "floating": [{ "path": "/b", "row": 4, "col": 10, "rows": 5, "cols": 20 }],
        "hidden": [],
    }}]});
    let view = serde_json::from_value::<View>(json).expect("a view");
    let model = feed(two_panes(), [Input::Viewed(view)]);
    let float = model.layout().expect("a layout").drawn[1].1;
    let (model, effects) = step(model, press(float.col - 1, float.row));
    assert_eq!(model.focus(), Some(&p("/b")));
    assert!(model.selection().is_none(), "the border is not a cell");
    assert!(sent(&effects).is_empty());
}

#[test]
fn every_work_key_shows_with_its_words_and_is_clicked_there() {
    let drawn = buffer(&two_panes());
    let foot_row: String = (0..COLS).map(|x| symbol(&drawn, x, ROWS - 1)).collect();
    assert_eq!(
        foot_row.trim_end(),
        " Ctrl+Space  menu  a  session  Space  find  :  commands  ?  keys"
    );
    assert_eq!(foot(&two_panes(), COLS).len(), 5, "the menu and its four");
    let at = column_of(&two_panes(), "?");
    let (model, _) = step(two_panes(), press(at, ROWS - 1));
    assert_eq!(*model.mode(), Mode::Help { scroll: 0 });
}

#[test]
fn the_spare_keys_at_work_are_menu_keys() {
    let placed = foot(&two_panes(), u16::MAX);
    let (menu, spare) = placed.split_first().expect("a foot");
    assert_eq!(menu.item.key, "Ctrl+Space");
    for place in spare {
        let Press::Action(key) = place.item.press else {
            panic!("{place:?} is no menu key");
        };
        let command = command_of(key).expect("a command");
        assert_eq!(place.item.does, command.word);
    }
}

#[test]
fn a_press_of_any_button_on_a_pane_gives_it_focus() {
    let (model, effects) = step(
        two_panes(),
        mouse(MouseEventKind::Down(MouseButton::Middle), 90, 5),
    );
    assert_eq!(model.focus(), Some(&p("/b")));
    assert!(sent(&effects).is_empty(), "/b did not ask");
    assert!(
        model.selection().is_none(),
        "the middle button selects nothing"
    );
    // The right one opens /b's menu, which focuses it only when an item runs.
    let before = two_panes().focus().cloned();
    let (model, effects) = step(
        two_panes(),
        mouse(MouseEventKind::Down(MouseButton::Right), 90, 5),
    );
    assert!(matches!(model.mode(), Mode::Menu(_)), "{:?}", model.mode());
    assert_eq!(model.focus().cloned(), before);
    assert!(sent(&effects).is_empty(), "/b did not ask");
    assert!(
        model.selection().is_none(),
        "the right button selects nothing"
    );
    let model = feed(two_panes(), [screen("/b", "\x1b[?1002h\x1b[?1006h")]);
    let b = model.layout().expect("a layout").drawn[1].1;
    let right = MouseEventKind::Down(MouseButton::Right);
    let (model, effects) = step(model, mouse(right, b.col, b.row));
    assert_eq!(model.focus(), Some(&p("/b")));
    assert_eq!(sent(&effects), vec![(p("/b"), b"\x1b[<2;1;1M".to_vec())]);
}

#[test]
fn a_press_of_any_button_in_arrange_or_resize_reaches_no_process() {
    for (keys, mode) in [
        (vec![letter('m')], Mode::Arrange),
        (vec![letter('m'), letter('r')], Mode::Resize),
    ] {
        let sizing = || {
            feed(
                two_panes(),
                [screen("/b", "\x1b[?1002h\x1b[?1006h"), Input::Key(PREFIX)]
                    .into_iter()
                    .chain(keys.clone()),
            )
        };
        assert_eq!(*sizing().mode(), mode);
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let down = mouse(MouseEventKind::Down(button), 90, 5);
            let (after, effects) = step(sizing(), down);
            assert!(
                sent(&effects).is_empty(),
                "{mode:?} {button:?}: {:?}",
                sent(&effects)
            );
            assert_eq!(after.focus(), Some(&p("/b")), "{mode:?} {button:?}");
            assert_eq!(*after.mode(), mode, "{button:?}");
        }
    }
}

/// Only the left button presses the frontend's own things: the middle on
/// the foot, a tab or the panel does nothing, and the right opens a menu
/// there and makes no call, so a stray press never ends a process; on a
/// pane the middle does what the left does.
#[test]
fn another_button_acts_only_on_a_pane() {
    let middle = |column, row| mouse(MouseEventKind::Down(MouseButton::Middle), column, row);
    let right = |column, row| mouse(MouseEventKind::Down(MouseButton::Right), column, row);
    // In the menu, or else in the panel.
    let model = |menu: bool| {
        let open = if menu { vec![] } else { vec![letter('p')] };
        feed(two_panes(), [Input::Key(PREFIX)].into_iter().chain(open))
    };
    let (left, left_effects) = step(model(true), press(90, 5));
    let (other, other_effects) = step(model(true), middle(90, 5));
    assert_eq!(other.mode(), left.mode());
    assert_eq!(other.focus(), left.focus());
    assert_eq!(other_effects, left_effects);
    let session = column_of(&model(true), "Esc");
    let (_, tab, _) = tabs(&model(true))
        .into_iter()
        .find(|(tab, _, _)| *tab == p("/s"))
        .expect("the tab is drawn");
    for (menu, (column, row)) in [
        (true, (session, ROWS - 1)),
        (true, (tab, 0)),
        (false, (8, 3)),
        (false, (8, 20)),
    ] {
        let before = model(menu);
        let (after, effects) = step(model(menu), middle(column, row));
        assert_eq!(after.mode(), before.mode(), "{column}, {row}");
        assert_eq!(after.focus(), before.focus(), "{column}, {row}");
        assert!(
            effects.iter().all(|e| *e == Effect::Draw),
            "{column}, {row}: {effects:?}"
        );
        let (after, effects) = step(model(menu), right(column, row));
        let on_foot = row == ROWS - 1;
        assert_eq!(
            matches!(after.mode(), Mode::Menu(_)),
            !on_foot,
            "{column}, {row}"
        );
        assert!(
            effects.iter().all(|e| *e == Effect::Draw),
            "{column}, {row}: {effects:?}"
        );
    }
    let confirming = feed(two_panes(), [Input::Key(PREFIX), letter('e')]);
    let yes = column_of(&confirming, "y");
    let (after, effects) = step(confirming, right(yes, ROWS - 1));
    assert!(matches!(after.mode(), Mode::Confirm(_)), "{effects:?}");
    assert!(effects.iter().all(|e| *e == Effect::Draw), "{effects:?}");
}

#[test]
fn every_panel_fold_mark_is_pressed_where_it_is_drawn() {
    let model = feed(
        two_panes(),
        [process("/a/k", Kind::Plain), process("/a/k/z", Kind::Plain)],
    );
    let drawn = buffer(&model);
    let is_mark =
        |x: u16, y: u16| ["\u{25be}", "\u{25b8}"].contains(&symbol(&drawn, x, y).as_str());
    let mut marks = 0;
    for y in TOP..ROWS - 1 {
        let Some(x) = (0..LEFT).find(|x| is_mark(*x, y)) else {
            continue;
        };
        for at in [x, x + 1] {
            let answer = spot(&model, at, y);
            assert!(matches!(answer, Spot::Fold(_)), "row {y}, column {at}");
        }
        if x > 0 {
            assert!(matches!(spot(&model, x - 1, y), Spot::Row(_)), "row {y}");
        }
        // The name follows the mark, and is no part of it.
        assert!(symbol(&drawn, x + 2, y) != " ", "row {y}");
        assert!(matches!(spot(&model, x + 2, y), Spot::Row(_)), "row {y}");
        marks += 1;
    }
    assert_eq!(marks, 3, "`/`, `/a` and `/a/k` fold");
    // `/a/k` is two deep, and each level takes two columns.
    assert_eq!(spot(&model, 4, TOP + 2), Spot::Fold(p("/a/k")));
    let model = feed(model, [press(4, TOP + 2)]);
    assert!(!model.rows().contains(&p("/a/k/z")), "the mark folds it");
}

#[test]
fn a_line_meets_the_panels_edge_in_a_tee() {
    let json = serde_json::json!({ "tabs": [{ "path": "/", "arrangement": {
        "tiled": { "Down": [[1, { "Pane": "/a" }], [1, { "Pane": "/b" }]] },
        "floating": [],
        "hidden": [],
    }}]});
    let view = serde_json::from_value::<View>(json).expect("a view");
    let model = feed(two_panes(), [Input::Viewed(view)]);
    let a = model.layout().expect("a layout").drawn[0].1;
    let across = a.row + a.rows.get();
    let drawn = buffer(&model);
    assert_eq!(symbol(&drawn, LEFT, across), "\u{2500}", "the line");
    assert_eq!(symbol(&drawn, LEFT - 1, across), "\u{251c}", "joined");
    assert_eq!(symbol(&drawn, LEFT - 1, across - 1), "\u{2502}");
}

#[test]
fn a_pane_not_live_scrolled_back_is_marked() {
    let lines: String = (0..40).map(|n| format!("line {n}\r\n")).collect();
    let exited = Input::Output(p("/a"), Output::Exited(Code::Exit(0)));
    let model = feed(two_panes(), [screen("/a", &lines), exited]);
    let (model, _) = step(model, mouse(MouseEventKind::ScrollUp, LEFT + 1, TOP + 2));
    let drawn = buffer(&model);
    let mark: String = (LEFT..LEFT + 37).map(|x| symbol(&drawn, x, TOP)).collect();
    assert!(mark.contains("exited 0"), "{mark}");
    assert!(mark.contains("3 rows back"), "{mark}");
}

#[test]
fn the_wheel_over_a_process_whose_reports_carry_none_is_as_if_it_did_not_ask() {
    let lines: String = (0..40).map(|n| format!("line {n}\r\n")).collect();
    let model = feed(two_panes(), [screen("/a", &format!("{lines}\x1b[?9h"))]);
    let (model, effects) = step(model, mouse(MouseEventKind::ScrollUp, LEFT + 1, TOP + 2));
    assert!(sent(&effects).is_empty(), "{effects:?}");
    let back = model
        .pane(&p("/a"))
        .expect("a pane")
        .parser
        .screen()
        .scrollback();
    assert_eq!(back, 3, "it reads the history");
    let model = feed(model, [screen("/b", "\x1b[?9h\x1b[?1049h")]);
    let b = model.layout().expect("a layout").drawn[1].1;
    let (_, effects) = step(model, mouse(MouseEventKind::ScrollDown, b.col, b.row));
    assert_eq!(
        sent(&effects),
        vec![(p("/b"), b"\x1b[B\x1b[B\x1b[B".to_vec())]
    );
}

/// The label a test gives the node at `path`: its last segment, cut to a
/// label's length.
fn label_of(path: &Path) -> Label {
    let last = path.segments().last().map_or("/", |s| s.as_str());
    Label::parse(last.chars().take(64).collect::<String>()).expect("a label")
}
