//! Zoom: one pane over the whole tab for a while, the rest kept.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux::{Area, View};
use mux_frontend_tui::logic::chrome::{Spot, foot, spot, tab_label, tabs};
use mux_frontend_tui::{Effect, Input, Mode, Model, Op, PREFIX, TermSize, step};
use std::num::NonZeroU16;
use wire::Path;
use workspaces::{Command, Event, Folder, Kind, Output, Process, Size, Status};

const ROWS: u16 = 24;
const COLS: u16 = 100;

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

fn project(path: &str) -> Input {
    Input::Watched(Event::Project(workspaces::Project {
        path: p(path),
        label: workspaces::Label::parse(path.trim_start_matches('/')).expect("a label"),
        folder: folder(),
    }))
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> Model {
    for input in inputs {
        model = step(model, input).0;
    }
    model
}

/// `/a` and `/b` side by side in tab `/`, `/a` in focus, and the tab of
/// project `/s` with `/s/c`.
fn two_panes() -> Model {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start_view(size);
    feed(
        model,
        [
            Input::Viewed(
                serde_json::from_value::<View>(
                    serde_json::json!({ "tabs": [{ "path": "/" }, { "path": "/s" }] }),
                )
                .expect("a view"),
            ),
            process("/a"),
            process("/b"),
            project("/s"),
            process("/s/c"),
            Input::Watched(Event::Live),
        ],
    )
}

fn start_view(size: TermSize) -> (Model, Vec<Effect>) {
    mux_frontend_tui::start("main", false, size, folder()).expect("a view starts")
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn letter(c: char) -> Input {
    code(KeyCode::Char(c))
}

fn menu(c: char) -> [Input; 2] {
    [Input::Key(PREFIX), letter(c)]
}

fn press(column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

/// The whole tab: the terminal less the panel, the tab line and the foot.
fn whole() -> Area {
    Area {
        row: 1,
        col: 24,
        rows: NonZeroU16::new(ROWS - 2).expect("rows"),
        cols: NonZeroU16::new(COLS - 24).expect("cols"),
    }
}

fn drawn(model: &Model) -> Vec<(Path, Area)> {
    model.layout().expect("a layout").drawn
}

fn zoom(model: Model) -> (Model, Vec<Effect>) {
    let (model, _) = step(model, Input::Key(PREFIX));
    step(model, letter('z'))
}

#[test]
fn z_zooms_the_focus_over_the_whole_tab() {
    let model = two_panes();
    assert_eq!(model.focus(), Some(&p("/a")));
    let (model, effects) = zoom(model);
    let layout = model.layout().expect("a layout");
    assert_eq!(layout.drawn, vec![(p("/a"), whole())]);
    assert_eq!((layout.floating, layout.left), (0, 0));
    let resized = Effect::Call(Op::Resize {
        path: p("/a"),
        size: Size::new(22, 76).expect("a size"),
    });
    assert!(effects.contains(&resized), "{effects:?}");
    // The other pane is kept, not drawn.
    assert!(effects.contains(&Effect::Detach(p("/b"))), "{effects:?}");
    assert!(
        effects
            .iter()
            .all(|e| !matches!(e, Effect::Call(Op::Arrange(..))))
    );
    assert_eq!(spot(&model, 61, 5), Spot::Pane(p("/a")), "no line to grip");
}

#[test]
fn z_again_restores_the_layout() {
    let before = drawn(&two_panes());
    let (model, _) = zoom(two_panes());
    // The process takes the size it was asked.
    let model = feed(
        model,
        [Input::Output(
            p("/a"),
            Output::Resized(Size::new(22, 76).expect("a size")),
        )],
    );
    let (model, effects) = zoom(model);
    assert_eq!(drawn(&model), before);
    assert!(
        effects.contains(&Effect::Call(Op::Attach(p("/b")))),
        "{effects:?}"
    );
    let resized = Effect::Call(Op::Resize {
        path: p("/a"),
        size: Size::new(22, 37).expect("a size"),
    });
    assert!(effects.contains(&resized), "{effects:?}");
}

#[test]
fn focusing_another_pane_restores_the_layout() {
    let before = drawn(&two_panes());
    let alt_right = Input::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::ALT));
    for inputs in [
        menu('n').to_vec(),
        vec![alt_right],
        // A panel row chosen: `/b` is the second row.
        vec![press(3, 3)],
    ] {
        let (zoomed, _) = zoom(two_panes());
        let model = feed(zoomed, inputs.clone());
        assert_eq!(model.focus(), Some(&p("/b")), "{inputs:?}");
        assert_eq!(drawn(&model), before, "{inputs:?}");
        // Focus coming back does not zoom again.
        let model = feed(model, menu('n'));
        assert_eq!(drawn(&model), before, "{inputs:?}");
    }
}

#[test]
fn a_layout_change_that_removes_the_pane_restores_the_layout() {
    let (model, _) = zoom(two_panes());
    let model = feed(model, [Input::Watched(Event::Ended(p("/a")))]);
    assert_eq!(drawn(&model).len(), 1);
    let model = feed(model, [process("/a")]);
    let model = feed(model, menu('n'));
    assert_eq!(drawn(&model).len(), 2, "a pane back is not zoomed");

    // Arranging shows what is arranged: hiding the pane, or any change.
    let (model, _) = zoom(two_panes());
    let model = feed(model, menu('m'));
    assert_eq!(*model.mode(), Mode::Arrange);
    assert_eq!(drawn(&model).len(), 2);
}

#[test]
fn a_zoomed_tab_is_marked_and_keeps_its_zoom() {
    let (model, _) = zoom(two_panes());
    assert_eq!(tab_label(&model, &Path::root()), " / [z] ");
    assert_eq!(tab_label(&model, &p("/s")), " s ");
    // Another tab shown and back: the zoom stays with its tab.
    let model = feed(model, menu('t'));
    assert_eq!(model.shown(), Some(&p("/s")));
    assert_eq!(tab_label(&model, &Path::root()), " / [z] ");
    let (root, x, _) = tabs(&model).remove(0);
    assert_eq!(root, Path::root());
    let model = feed(model, [press(x + 1, 0)]);
    assert_eq!(model.shown(), Some(&Path::root()));
    assert_eq!(drawn(&model), vec![(p("/a"), whole())]);
}

#[test]
fn zoom_is_a_menu_key_and_its_foot_item_is_clicked() {
    let wide = TermSize {
        rows: ROWS,
        cols: 200,
    };
    let model = feed(two_panes(), [Input::Resized(wide)]);
    let item = foot(&model, 200)
        .into_iter()
        .find(|p| p.item.key == "z")
        .expect("z is at the foot");
    assert_eq!(item.item.does, "zoom");
    let (model, _) = step(model, press(item.x + 1, ROWS - 1));
    assert_eq!(drawn(&model).len(), 1);
    // The menu's arrows reach it too.
    let model = feed(two_panes(), [Input::Key(PREFIX)]);
    let at = foot(&model, COLS)
        .iter()
        .position(|p| p.item.key == "z")
        .expect("z is in the menu");
    let mut model = model;
    for _ in 0..at {
        model = feed(model, [code(KeyCode::Right)]);
    }
    let model = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(drawn(&model), vec![(p("/a"), whole())]);
}

#[test]
fn zoom_with_no_process_in_focus_does_nothing() {
    let size = TermSize {
        rows: ROWS,
        cols: COLS,
    };
    let (model, _) = start_view(size);
    let empty = feed(
        model,
        [
            Input::Viewed(
                serde_json::from_value::<View>(serde_json::json!({ "tabs": [{ "path": "/" }] }))
                    .expect("a view"),
            ),
            Input::Watched(Event::Live),
        ],
    );
    assert_eq!(empty.focus(), None);
    let (model, effects) = zoom(empty);
    assert!(
        effects.iter().all(|e| !matches!(e, Effect::Call(_))),
        "{effects:?}"
    );
    assert_eq!(*model.mode(), Mode::Work);
    assert_eq!(tab_label(&model, &Path::root()), " / ");
    // A process that comes after is laid out as ever, zooming nothing.
    let model = feed(model, [process("/a"), process("/b")]);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(tab_label(&model, &Path::root()), " / ");
    assert_eq!(drawn(&model).len(), 2);
}
