//! Sizes the user sets: a line between panes dragged, a float's border
//! dragged, and resize mode's arrows; each stored as the tab's arrangement.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux::{Arrangement, View};
use mux_frontend_tui::logic::chrome::{Spot, foot, spot};
use mux_frontend_tui::{
    Effect, Input, Mode, Model, Op, PREFIX, Reply, TermSize, draw, start, step,
};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use wire::Path;
use workspaces::{Command, Event, Folder, Kind, Process, Size, Status};

const ROWS: u16 = 24;
const COLS: u16 = 100;
/// The first column of the tab, past the panel.
const LEFT: u16 = 24;

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn folder() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn process(path: &str) -> Input {
    let path = p(path);
    Input::Watched(Event::Changed(Process {
        label: workspaces::Label::parse(path.to_string().trim_start_matches('/')).expect("a label"),
        path,
        command: Command::new("sh"),
        status: Status::Running,
        kind: Kind::Plain,
        folder: folder(),
    }))
}

fn view_of(json: serde_json::Value) -> Input {
    Input::Viewed(serde_json::from_value::<View>(json).expect("a view"))
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> Model {
    for input in inputs {
        model = step(model, input).0;
    }
    model
}

/// `/a` and `/b` side by side in tab `/`, each 38 columns, the line between
/// them on column 61.
fn two_panes() -> Model {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start("main", false, size, folder()).expect("a view starts");
    feed(
        model,
        [
            view_of(serde_json::json!({ "tabs": [{ "path": "/" }] })),
            process("/a"),
            process("/b"),
            Input::Watched(Event::Live),
        ],
    )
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

fn dragged(column: u16, row: u16) -> Input {
    mouse(MouseEventKind::Drag(MouseButton::Left), column, row)
}

fn release(column: u16, row: u16) -> Input {
    mouse(MouseEventKind::Up(MouseButton::Left), column, row)
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn letter(c: char) -> Input {
    code(KeyCode::Char(c))
}

/// The arrangement each `arrange` of `/` asked for.
fn arranged(effects: &[Effect]) -> Vec<Arrangement> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Call(Op::Arrange(tab, Some(a))) if tab.is_root() => Some(a.clone()),
            _ => None,
        })
        .collect()
}

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::Call(Op::Send { .. })))
        .count()
}

/// The last column `model` draws `path` in, and its width.
fn right_of(model: &Model, path: &str) -> (u16, u16) {
    let layout = model.layout().expect("a layout");
    let (_, area) = layout
        .drawn
        .iter()
        .find(|(q, _)| *q == p(path))
        .expect("drawn");
    (area.col + area.cols.get() - 1, area.cols.get())
}

#[test]
fn a_drag_of_a_line_follows_the_mouse_and_is_stored() {
    let model = two_panes();
    assert_eq!(right_of(&model, "/a"), (60, 37), "the line is column 61");
    assert!(matches!(spot(&model, 61, 5), Spot::Line(_)));

    let (model, effects) = step(model, press(61, 5));
    assert_eq!(sends(&effects), 0, "a line is no process's");
    assert!(arranged(&effects).is_empty(), "a press moves nothing");
    let (model, effects) = step(model, dragged(71, 9));
    assert_eq!(sends(&effects), 0);
    let asked = arranged(&effects);
    assert_eq!(asked.len(), 1, "{effects:?}");
    // The line is on the mouse's column, and `/a` gives its last to it.
    assert_eq!(right_of(&model, "/a"), (70, 47));
    assert!(matches!(spot(&model, 71, 5), Spot::Line(_)));
    assert!(model.selection().is_none());
    // The process is resized to its new area.
    let resized = effects.iter().any(|e| {
        matches!(e, Effect::Call(Op::Resize { path, size })
            if *path == p("/a") && Some(*size) == Size::new(22, 47))
    });
    assert!(resized, "{effects:?}");

    let (model, _) = step(model, release(71, 9));
    let (model, effects) = step(model, dragged(50, 9));
    assert!(arranged(&effects).is_empty(), "the release let go");
    assert_eq!(right_of(&model, "/a"), (70, 47));
}

#[test]
fn a_dragged_line_keeps_each_pane_its_minimum() {
    let model = feed(two_panes(), [press(61, 5), dragged(LEFT, 5)]);
    assert_eq!(right_of(&model, "/a").1, 19, "20 columns less the line");
    let model = feed(model, [dragged(COLS - 1, 5)]);
    assert_eq!(right_of(&model, "/b").1, 20);
}

#[test]
fn sizes_set_come_back_with_the_view() {
    let (_, effects) = step(feed(two_panes(), [press(61, 5)]), dragged(71, 9));
    let asked = arranged(&effects).remove(0);
    // A frontend started again reads the view the mux kept.
    let kept = serde_json::json!({ "tabs": [{ "path": "/", "arrangement": asked }] });
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (fresh, _) = start("main", false, size, folder()).expect("a view starts");
    let fresh = feed(
        fresh,
        [
            view_of(kept),
            process("/a"),
            process("/b"),
            Input::Watched(Event::Live),
        ],
    );
    assert_eq!(right_of(&fresh, "/a"), (70, 47));
}

#[test]
fn resize_mode_sizes_the_focus_by_its_arrows() {
    let model = feed(two_panes(), [Input::Key(PREFIX), letter('m'), letter('r')]);
    assert_eq!(*model.mode(), Mode::Resize);
    let (model, effects) = step(model, code(KeyCode::Right));
    assert_eq!(arranged(&effects).len(), 1, "{effects:?}");
    assert_eq!(right_of(&model, "/a"), (62, 39));
    let model = feed(model, [code(KeyCode::Left), code(KeyCode::Left)]);
    assert_eq!(right_of(&model, "/a"), (58, 35));
    let (model, effects) = step(model, letter('x'));
    assert!(effects.iter().all(|e| !matches!(e, Effect::Call(_))));
    assert_eq!(*model.mode(), Mode::Resize, "another key is dropped");
    // A change of nothing makes no call: no split runs up and down, on a
    // default tab or an arranged one, and a pane at its minimum grows no
    // smaller.
    let default = feed(two_panes(), [Input::Key(PREFIX), letter('m'), letter('r')]);
    let (_, effects) = step(default, code(KeyCode::Up));
    assert!(
        effects.iter().all(|e| !matches!(e, Effect::Call(_))),
        "{effects:?}"
    );
    let (_, effects) = step(model, code(KeyCode::Up));
    assert!(
        effects.iter().all(|e| !matches!(e, Effect::Call(_))),
        "{effects:?}"
    );
    let least = feed(
        two_panes(),
        [press(61, 5), dragged(LEFT, 5), release(LEFT, 5)],
    );
    let least = feed(least, [Input::Key(PREFIX), letter('m'), letter('r')]);
    assert_eq!(right_of(&least, "/a").1, 19);
    let (_, effects) = step(least, code(KeyCode::Left));
    assert!(
        effects.iter().all(|e| !matches!(e, Effect::Call(_))),
        "{effects:?}"
    );
    for leave in [KeyCode::Esc, KeyCode::Enter] {
        let left = feed(
            feed(two_panes(), [Input::Key(PREFIX), letter('m'), letter('r')]),
            [code(leave)],
        );
        assert_eq!(*left.mode(), Mode::Work);
    }
}

#[test]
fn resize_mode_names_its_keys_and_each_is_pressed() {
    let model = feed(two_panes(), [Input::Key(PREFIX), letter('m')]);
    let keys: Vec<&str> = foot(&model, COLS).iter().map(|p| p.item.key).collect();
    assert!(keys.contains(&"r"), "{keys:?}");
    let model = feed(model, [letter('r')]);
    let placed = foot(&model, COLS);
    let words: Vec<(&str, &str)> = placed.iter().map(|p| (p.item.key, p.item.does)).collect();
    assert_eq!(
        words,
        vec![("arrows", "size it"), ("Enter", "done"), ("Esc", "done")]
    );
    let mut terminal = Terminal::new(TestBackend::new(COLS, ROWS)).expect("a terminal");
    terminal.draw(|frame| draw(&model, frame)).expect("a draw");
    let foot_row: String = (0..COLS)
        .map(|x| {
            terminal.backend().buffer()[(x, ROWS - 1)]
                .symbol()
                .to_string()
        })
        .collect();
    assert!(
        foot_row.starts_with(" arrows  size it  Enter  done  Esc  done"),
        "{foot_row}"
    );
    for key in ["Enter", "Esc"] {
        let item = placed.iter().find(|p| p.item.key == key).expect("a key");
        let resizing = feed(two_panes(), [Input::Key(PREFIX), letter('m'), letter('r')]);
        let (left, _) = step(resizing, press(item.x + 1, ROWS - 1));
        assert_eq!(*left.mode(), Mode::Work, "{key}");
    }
    let arrows = placed
        .iter()
        .find(|p| p.item.key == "arrows")
        .expect("arrows");
    let (stays, _) = step(model, press(arrows.x + 1, ROWS - 1));
    assert_eq!(*stays.mode(), Mode::Resize, "the arrows' item is a name");
}

/// `/a` tiled, `/b` floating with its inside at rows 5..10 and columns
/// 34..54 of the terminal.
fn with_a_float() -> Model {
    feed(
        two_panes(),
        [view_of(
            serde_json::json!({ "tabs": [{ "path": "/", "arrangement": {
                "tiled": { "Pane": "/a" },
                "floating": [{ "path": "/b", "row": 4, "col": 10, "rows": 5, "cols": 20 }],
                "hidden": [],
            }}]}),
        )],
    )
}

#[test]
fn a_drag_of_a_floats_corner_stretches_it() {
    let model = with_a_float();
    let float = model.layout().expect("a layout").drawn[1].1;
    assert_eq!((float.row, float.col), (5, 34));
    let corner = (float.col + float.cols.get(), float.row + float.rows.get());
    let (model, effects) = step(model, press(corner.0, corner.1));
    assert_eq!(model.focus(), Some(&p("/b")));
    assert_eq!(sends(&effects), 0);
    let (model, effects) = step(model, dragged(corner.0 + 6, corner.1 + 3));
    let asked = arranged(&effects);
    assert_eq!(asked.len(), 1, "{effects:?}");
    let float = &asked[0].floating[0];
    assert_eq!(
        (float.row, float.col, float.rows.get(), float.cols.get()),
        (4, 10, 8, 26)
    );
    assert!(model.selection().is_none());

    // The left side alone moves only the left.
    let model = with_a_float();
    let (model, _) = step(model, press(33, 7));
    let (_, effects) = step(model, dragged(30, 2));
    let float = &arranged(&effects)[0].floating[0];
    assert_eq!(
        (float.row, float.col, float.rows.get(), float.cols.get()),
        (4, 7, 5, 23)
    );
}

#[test]
fn resize_mode_moves_a_floats_right_and_bottom_border() {
    let model = feed(
        with_a_float(),
        [press(40, 7), Input::Key(PREFIX), letter('m'), letter('r')],
    );
    assert_eq!(model.focus(), Some(&p("/b")));
    let (_, effects) = step(model, code(KeyCode::Down));
    let float = &arranged(&effects)[0].floating[0];
    assert_eq!((float.rows.get(), float.cols.get()), (6, 20));
}

/// `/a` to `/d` side by side in tab `/`, as the default lays them out.
fn four_panes() -> Model {
    feed(two_panes(), [process("/c"), process("/d")])
}

/// The column of the line after the `after`th pane of the root split.
fn line_after(model: &Model, after: usize) -> u16 {
    model
        .edges()
        .into_iter()
        .find(|e| e.split.is_empty() && e.after == after)
        .expect("a line")
        .at
}

#[test]
fn a_grip_lets_go_when_a_pane_ends_mid_drag() {
    let model = four_panes();
    let at = line_after(&model, 1);
    let (model, effects) = step(model, press(at, 5));
    assert!(arranged(&effects).is_empty());
    let (model, effects) = step(model, dragged(at + 2, 5));
    assert_eq!(arranged(&effects).len(), 1, "the b|c line moves");
    // `/a` ends: the line after the second pane is now c|d's.
    let model = feed(model, [Input::Watched(Event::Ended(p("/a")))]);
    let before = model.layout().expect("a layout").drawn;
    let (model, effects) = step(model, dragged(at + 6, 5));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
    assert_eq!(model.layout().expect("a layout").drawn, before);
    // The release ends nothing more, and a new press grips again.
    let (model, _) = step(model, release(at + 6, 5));
    let at = line_after(&model, 0);
    let (_, effects) = step(feed(model, [press(at, 5)]), dragged(at + 2, 5));
    assert_eq!(arranged(&effects).len(), 1);
}

#[test]
fn a_grip_lets_go_when_another_arrangement_lands() {
    let model = four_panes();
    let at = line_after(&model, 0);
    let model = feed(model, [press(at, 5)]);
    // Another frontend's arrangement puts `/d` first.
    let model = feed(
        model,
        [view_of(
            serde_json::json!({ "tabs": [{ "path": "/", "arrangement": {
                "tiled": { "Across": [[1, { "Pane": "/d" }], [1, { "Pane": "/a" }],
                                      [1, { "Pane": "/b" }], [1, { "Pane": "/c" }]] },
                "floating": [],
                "hidden": [],
            }}]}),
        )],
    );
    let (_, effects) = step(model, dragged(at + 4, 5));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
}

/// The answer of an `arrange` of `/` as `asked`, stored.
fn stored(asked: &Arrangement) -> Input {
    let op = Op::Arrange(wire::Path::root(), Some(asked.clone()));
    Input::Answer(op, Reply::Value(serde_json::Value::Null))
}

/// The view the mux sends once `/` is arranged as `arrangement`.
fn echo(arrangement: &Arrangement) -> Input {
    view_of(serde_json::json!({ "tabs": [{ "path": "/", "arrangement": arrangement }] }))
}

/// Two quick steps of a drag, each asked; then the views of both and the
/// answers of both come in `order`. The grip holds through them all, and the
/// next step still moves the line.
fn drag_through(order: &[&str]) {
    let model = feed(two_panes(), [press(61, 5)]);
    let (model, effects) = step(model, dragged(66, 5));
    let first = arranged(&effects).remove(0);
    let (model, effects) = step(model, dragged(71, 5));
    let second = arranged(&effects).remove(0);
    let mut model = model;
    for (at, input) in order.iter().enumerate() {
        let input = match *input {
            "first view" => echo(&first),
            "second view" => echo(&second),
            "first answer" => stored(&first),
            "second answer" => stored(&second),
            other => panic!("{other}"),
        };
        model = step(model, input).0;
        assert_eq!(right_of(&model, "/a"), (70, 47), "{order:?} after {at}");
        // A move to where the line is asks nothing, but must not let go.
        let (held, effects) = step(model, dragged(71, 5));
        assert!(arranged(&effects).is_empty(), "{effects:?}");
        model = held;
    }
    let (model, effects) = step(model, dragged(76, 5));
    assert_eq!(arranged(&effects).len(), 1, "{order:?}: {effects:?}");
    assert_eq!(right_of(&model, "/a"), (75, 52));
}

#[test]
fn a_grip_holds_through_its_own_views_in_any_order() {
    // The first step's view comes before the second's answer.
    drag_through(&["first view", "first answer", "second answer", "second view"]);
    drag_through(&["first answer", "first view", "second answer", "second view"]);
    // The answers come before the views.
    drag_through(&["first answer", "second answer", "first view", "second view"]);
    drag_through(&["second view", "first answer", "second answer"]);
    // A view skipped.
    drag_through(&["first answer", "second answer", "second view"]);
}

#[test]
fn a_grip_lets_go_when_another_arrangement_lands_mid_drag() {
    let other = || {
        echo(
            &serde_json::from_value::<Arrangement>(serde_json::json!({
                "tiled": { "Across": [[1, { "Pane": "/b" }], [1, { "Pane": "/a" }]] },
                "floating": [],
                "hidden": [],
            }))
            .expect("an arrangement"),
        )
    };
    let model = feed(two_panes(), [press(61, 5)]);
    let (model, effects) = step(model, dragged(66, 5));
    let first = arranged(&effects).remove(0);
    // Another's view comes while the call is out, and then the answer.
    let model = feed(model, [other(), stored(&first)]);
    let (_, effects) = step(model, dragged(71, 5));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
    // Or after the answer and the step's own view.
    let model = feed(two_panes(), [press(61, 5)]);
    let (model, effects) = step(model, dragged(66, 5));
    let first = arranged(&effects).remove(0);
    let model = feed(model, [stored(&first), echo(&first), other()]);
    let (_, effects) = step(model, dragged(71, 5));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_grip_lets_go_when_the_zoom_the_mode_or_the_terminal_changes() {
    for keys in [
        vec![Input::Key(PREFIX), letter('z')],
        vec![Input::Key(PREFIX), letter('m')],
    ] {
        let model = two_panes();
        let model = feed(model, [press(61, 5)]);
        let model = feed(model, keys);
        let (_, effects) = step(model, dragged(71, 5));
        assert!(arranged(&effects).is_empty(), "{effects:?}");
    }
    // The terminal resized moves every line.
    let model = feed(
        two_panes(),
        [
            press(61, 5),
            Input::Resized(TermSize {
                rows: ROWS,
                cols: COLS + 20,
            }),
        ],
    );
    let (_, effects) = step(model, dragged(71, 5));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
    // A float's border, too.
    let model = with_a_float();
    let model = feed(
        model,
        [
            press(33, 7),
            Input::Key(PREFIX),
            letter('m'),
            code(KeyCode::Esc),
        ],
    );
    let (_, effects) = step(model, dragged(30, 2));
    assert!(arranged(&effects).is_empty(), "{effects:?}");
}
