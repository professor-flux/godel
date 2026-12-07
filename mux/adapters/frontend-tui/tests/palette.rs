//! The two palettes: go to, every project and session, and commands, every
//! key of the menu by name; and the one table of commands they come from.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use hub::{Entry as HubEntry, Event as Heard, Seq, Time, Version};
use mux_frontend_tui::logic::chrome::{
    COMMANDS, NOTHING_MATCHES, PaletteRow, key_name, palette_rect, palette_rows,
};
use mux_frontend_tui::logic::palette::{Entry, PaletteKind, entries, picked_row};
use mux_frontend_tui::{Effect, Input, Mode, Model, Op, PREFIX, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use serde_json::json;
use std::num::NonZeroU64;
use wire::{Name, Path, Topic};
use workspaces::{Code, Command, Event, Folder, Kind, Label, Output, Process, Project, Status};

const TERM: TermSize = TermSize {
    rows: 30,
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

fn typed(text: &str) -> Vec<Input> {
    text.chars().map(key).collect()
}

fn click(column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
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

fn viewed(tabs: &[&str]) -> Input {
    let tabs: Vec<_> = tabs.iter().map(|t| json!({"path": t})).collect();
    Input::Viewed(serde_json::from_value(json!({ "tabs": tabs })).expect("a view"))
}

fn project(path: &str, label: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: folder(),
    }))
}

fn process(path: &str, label: &str, kind: Kind) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        command: Command::new("sh"),
        status: Status::Running,
        kind,
        folder: folder(),
    }))
}

fn session(path: &str, label: &str) -> Input {
    process(path, label, Kind::Session)
}

/// `owner`'s status, as the bridge publishes it.
fn status(owner: &str, state: &str) -> Input {
    Input::Heard(Heard::Published {
        topic: Topic::new(p(owner), Name::parse("status").expect("a name")),
        entry: HubEntry {
            seq: Seq(1),
            time: Time(0),
            version: Version(NonZeroU64::MIN),
            value: json!({ "state": state }),
        },
    })
}

/// Projects `dev`, with sessions `feature-a`, `old-work` and `quiet`, and
/// `research`, with `lit-review`, each a tab, `dev`'s shown: `feature-a`
/// working for 5 s, `lit-review` for 2 m, `old-work` for 1 h, and `quiet`
/// with no state.
fn world() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let inputs = vec![
        viewed(&["/g", "/r", "/"]),
        project("/g", "dev"),
        project("/r", "research"),
        session("/g/fa", "feature-a"),
        session("/g/old", "old-work"),
        session("/g/quiet", "quiet"),
        session("/r/lr", "lit-review"),
        Input::Watched(Event::Live),
        Input::Heard(Heard::Live(Seq(1))),
        Input::Tick(1),
        status("/g/old", "working"),
        Input::Tick(3_480_001),
        status("/r/lr", "working"),
        Input::Tick(3_595_001),
        status("/g/fa", "working"),
        Input::Tick(3_600_001),
    ];
    feed(model, inputs).0
}

fn palette_entries(model: &Model) -> Vec<Entry> {
    entries(model, model.palette().expect("a palette open"))
}

fn place(path: &str) -> Entry {
    Entry::Place(p(path))
}

fn drawn(model: &Model) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

/// The text of row `y` of `buffer`, from column `x` for `cols`.
fn text_at(buffer: &Buffer, x: u16, y: u16, cols: u16) -> String {
    (x..x + cols).map(|x| buffer[(x, y)].symbol()).collect()
}

/// The terminal row the palette shows `row` on.
fn row_of(model: &Model, row: &PaletteRow) -> u16 {
    palette_rows(model)
        .into_iter()
        .find(|(_, r)| r == row)
        .map(|(y, _)| y)
        .expect("a row shown")
}

/// What the user can see change after a key: the mode, the tab shown, the
/// focus, the panel, the zoom, the error, and the calls and exits.
fn seen(model: &Model, effects: &[Effect]) -> String {
    let zoom = model.shown().and_then(|tab| model.zoom_of(tab));
    let done: Vec<_> = effects
        .iter()
        .filter(|e| !matches!(e, Effect::Draw | Effect::Wake(_)))
        .collect();
    format!(
        "{:?} {:?} {:?} {:?} {zoom:?} {:?} {done:?}",
        model.mode(),
        model.shown(),
        model.focus(),
        model.panel(),
        model.error(),
    )
}

/// A frontend showing `dev`, with a session and a plain process drawn, and
/// the focus exited, so every command has something to act on.
fn with_everything() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let (model, _) = feed(
        model,
        [
            viewed(&["/g", "/"]),
            project("/g", "dev"),
            session("/g/fa", "feature-a"),
            process("/g/sh", "sh", Kind::Plain),
            Input::Watched(Event::Live),
        ],
    );
    let focus = model.focus().expect("a focus").clone();
    feed(model, [Input::Output(focus, Output::Exited(Code::Exit(0)))]).0
}

#[test]
fn every_command_is_bound_and_every_binding_a_command() {
    let keys: Vec<char> = COMMANDS.iter().map(|c| c.key).collect();
    for c in ' '..='~' {
        let model = with_everything();
        let before = seen(&model, &[]);
        let (model, effects) = feed(model, [prefix(), key(c)]);
        let after = seen(&model, &effects);
        assert_eq!(
            before != after,
            keys.contains(&c),
            "{c:?}: {before} then {after}"
        );
    }
}

#[test]
fn space_after_the_prefix_opens_go_to() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    let open = model.palette().expect("a palette open");
    assert_eq!(open.kind, PaletteKind::GoTo);
    assert_eq!(open.query, "");
}

#[test]
fn colon_opens_commands() {
    let (model, _) = feed(world(), [prefix(), key(':')]);
    let open = model.palette().expect("a palette open");
    assert_eq!(open.kind, PaletteKind::Commands);
}

#[test]
fn go_to_lists_projects_and_sessions_newest_change_first() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    assert_eq!(model.age(&p("/g/fa")), Some(5_000));
    let listed = palette_entries(&model);
    let sessions: Vec<_> = (listed.iter())
        .filter(|e| !matches!(e, Entry::Place(path) if path.segments().len() == 1))
        .cloned()
        .collect();
    assert_eq!(
        sessions,
        vec![
            place("/g/fa"),
            place("/r/lr"),
            place("/g/old"),
            place("/g/quiet")
        ]
    );
    assert!(listed.contains(&place("/g")) && listed.contains(&place("/r")));
    assert_eq!(listed.len(), 6);
    // Each row its glyph, its labels from the root, and its age.
    let buffer = drawn(&model);
    let rect = palette_rect(&model);
    let y = row_of(&model, &PaletteRow::Entry(1));
    let row = text_at(&buffer, rect.x, y, rect.width);
    assert!(row.contains("dev/feature-a"), "{row:?}");
    assert!(row.trim_end().ends_with("5s \u{2502}"), "{row:?}");
}

#[test]
fn letters_filter_in_order_ignoring_case() {
    let (model, _) = feed(world(), [prefix(), key(' '), key('F'), key('a')]);
    let listed = palette_entries(&model);
    assert!(listed.contains(&place("/g/fa")), "{listed:?}");
    assert!(!listed.contains(&place("/r/lr")), "{listed:?}");
    let (model, _) = feed(model, typed("zzz"));
    assert_eq!(palette_entries(&model), vec![]);
    let buffer = drawn(&model);
    let rect = palette_rect(&model);
    let y = row_of(&model, &PaletteRow::Empty);
    assert!(text_at(&buffer, rect.x, y, rect.width).contains(NOTHING_MATCHES));
}

#[test]
fn enter_on_a_session_shows_its_tab_and_focuses_it() {
    let inputs = [
        vec![prefix(), key(' ')],
        typed("lit"),
        vec![code(KeyCode::Enter)],
    ];
    let (model, _) = feed(world(), inputs.concat());
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.shown(), Some(&p("/r")));
    assert_eq!(model.focus(), Some(&p("/r/lr")));
}

#[test]
fn enter_on_a_project_shows_its_tab() {
    let inputs = [
        vec![prefix(), key(' ')],
        typed("research"),
        vec![code(KeyCode::Enter)],
    ];
    let (model, _) = feed(world(), inputs.concat());
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.shown(), Some(&p("/r")));
}

#[test]
fn a_gt_switches_to_commands_and_backspace_returns() {
    let (model, _) = feed(world(), [prefix(), key(' '), key('>')]);
    let open = model.palette().expect("a palette open");
    assert_eq!(
        (open.kind, open.query.as_str()),
        (PaletteKind::Commands, "")
    );
    assert!(open.from_go_to);
    let (model, _) = feed(model, [key('z'), code(KeyCode::Backspace)]);
    assert_eq!(model.palette().expect("open").kind, PaletteKind::Commands);
    let (model, _) = feed(model, [code(KeyCode::Backspace)]);
    let open = model.palette().expect("a palette open");
    assert_eq!((open.kind, open.query.as_str()), (PaletteKind::GoTo, ""));
    // Typed after a letter, `>` is a letter of the filter.
    let (model, _) = feed(model, [key('d'), key('>')]);
    let open = model.palette().expect("a palette open");
    assert_eq!((open.kind, open.query.as_str()), (PaletteKind::GoTo, "d>"));
}

#[test]
fn commands_list_every_command_with_its_key_but_commands() {
    let (model, _) = feed(world(), [prefix(), key(':')]);
    let wanted: Vec<Entry> = (COMMANDS.iter())
        .filter(|c| c.key != ':')
        .map(|c| Entry::Command(c.key))
        .collect();
    assert_eq!(palette_entries(&model), wanted);
    let buffer = drawn(&model);
    let rect = palette_rect(&model);
    let shown: Vec<_> = (palette_rows(&model).into_iter())
        .filter_map(|(y, row)| match row {
            PaletteRow::Entry(at) => Some((y, at)),
            _ => None,
        })
        .collect();
    assert_eq!(shown.len(), 10, "at most ten rows");
    let named: Vec<_> = COMMANDS.iter().filter(|c| c.key != ':').collect();
    for (y, at) in shown {
        let row = text_at(&buffer, rect.x, y, rect.width);
        let command = named[at];
        assert!(row.contains(command.name), "{row:?}");
        let end = format!("{} \u{2502}", key_name(command.key));
        assert!(row.trim_end().ends_with(&end), "{row:?}");
    }
}

#[test]
fn enter_on_a_command_runs_it() {
    let inputs = [
        vec![prefix(), key(':')],
        typed("zoom"),
        vec![code(KeyCode::Enter)],
    ];
    let (model, _) = feed(world(), inputs.concat());
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.zoom_of(&p("/g")), Some(&p("/g/fa")));
    let inputs = [
        vec![prefix(), key(':')],
        typed("new sess"),
        vec![code(KeyCode::Enter)],
    ];
    let (model, _) = feed(world(), inputs.concat());
    assert!(model.form().is_some(), "{:?}", model.mode());
}

/// Review focus 1: a pick that leaves the list while the palette is open
/// goes nowhere, says so, and no other row takes its place.
#[test]
fn a_palette_pick_that_goes_jumps_nowhere() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    let mut model = model;
    while model.palette().expect("open").picked != Some(place("/r/lr")) {
        model = feed(model, [code(KeyCode::Down)]).0;
    }
    // The list changes under the pick: a row comes above it, and it stays.
    let before = picked_row(&model, model.palette().expect("open"));
    let (model, _) = feed(
        model,
        [session("/g/new", "new"), status("/g/new", "working")],
    );
    let open = model.palette().expect("open");
    assert_eq!(open.picked, Some(place("/r/lr")), "the pick is what it is");
    assert_ne!(picked_row(&model, open), before, "its row moved");
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/r/lr")))]);
    let open = model.palette().expect("open");
    assert_eq!(picked_row(&model, open), None, "nothing lit in its place");
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.shown(), Some(&p("/g")));
    let open = model.palette().expect("open still");
    assert_eq!(open.error.as_deref(), Some("lit-review is gone"));
    assert_eq!(open.picked, None);
    let buffer = drawn(&model);
    let rect = palette_rect(&model);
    let y = row_of(&model, &PaletteRow::Error);
    assert!(text_at(&buffer, rect.x, y, rect.width).contains("lit-review is gone"));
    // Enter again picks no other row.
    let (model, _) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert!(model.palette().is_some());
}

/// Review focus 2: a command with nothing to act on is dim, makes no call,
/// and says why.
#[test]
fn a_command_with_nothing_in_focus_says_so() {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    assert_eq!(model.shown(), None);
    let inputs = [vec![prefix(), key(':')], typed("zoom")];
    let (model, _) = feed(model, inputs.concat());
    assert_eq!(palette_entries(&model), vec![Entry::Command('z')]);
    let buffer = drawn(&model);
    let rect = palette_rect(&model);
    let y = row_of(&model, &PaletteRow::Entry(0));
    let x = (rect.x..rect.right())
        .find(|x| buffer[(*x, y)].symbol() == "z")
        .expect("its name drawn");
    assert!(buffer[(x, y)].modifier.contains(Modifier::DIM));
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    let open = model.palette().expect("open still");
    assert_eq!(open.error.as_deref(), Some("nothing in focus"));
    let buffer = drawn(&model);
    let y = row_of(&model, &PaletteRow::Error);
    assert!(text_at(&buffer, rect.x, y, rect.width).contains("nothing in focus"));
}

#[test]
fn esc_and_a_click_outside_cancel() {
    let (model, _) = feed(world(), [prefix(), key(' '), code(KeyCode::Esc)]);
    assert_eq!(model.mode(), &Mode::Work);
    let (model, _) = feed(model, [prefix(), key(' ')]);
    let rect = palette_rect(&model);
    // On a panel row, which a click would otherwise choose.
    let (model, effects) = feed(model, [click(2, rect.bottom() + 2)]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(calls(&effects), vec![]);
    // Ctrl+Space while open is ignored.
    let (model, _) = feed(model, [prefix(), key(' '), prefix()]);
    assert!(model.palette().is_some());
}

#[test]
fn a_click_on_a_row_runs_it() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    let at = palette_entries(&model)
        .iter()
        .position(|e| *e == place("/r/lr"))
        .expect("listed");
    let y = row_of(&model, &PaletteRow::Entry(at));
    let x = palette_rect(&model).x + 3;
    let (model, _) = feed(model, [click(x, y)]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.shown(), Some(&p("/r")));
    assert_eq!(model.focus(), Some(&p("/r/lr")));
}

#[test]
fn the_go_to_box_as_drawn() {
    let (model, _) = feed(world(), [prefix(), key(' '), code(KeyCode::Down)]);
    insta::assert_snapshot!(format!("{}", drawn_backend(&model)));
}

fn drawn_backend(model: &Model) -> TestBackend {
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().clone()
}

/// How a test's world is made.
type Made = fn() -> Model;

/// A frontend showing `/`, with no process in it.
fn at_the_root() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    feed(
        model,
        [
            viewed(&["/"]),
            project("/g", "dev"),
            Input::Watched(Event::Live),
        ],
    )
    .0
}

/// Every command the commands palette offers either does something seen,
/// or is dim and Enter on it says why, in each of several worlds.
#[test]
fn every_command_does_something_or_says_why() {
    use mux_frontend_tui::logic::chrome::can_run;
    let worlds: [(&str, Made); 4] = [
        ("a live focus", world),
        ("an exited focus", with_everything),
        ("the root", at_the_root),
        ("no tab", || {
            start("main", false, TERM, folder()).expect("starts").0
        }),
    ];
    for (name, made) in worlds {
        for command in COMMANDS.iter().filter(|c| c.key != ':') {
            let model = made();
            let before = seen(&model, &[]);
            let (mut model, _) = feed(model, [prefix(), key(':')]);
            while model.palette().expect("open").picked != Some(Entry::Command(command.key)) {
                model = feed(model, [code(KeyCode::Down)]).0;
            }
            let runs = can_run(&model, command);
            let (model, effects) = feed(model, [code(KeyCode::Enter)]);
            if runs {
                let after = seen(&model, &effects);
                assert_ne!(before, after, "{name}: {} did nothing", command.name);
            } else {
                assert_eq!(calls(&effects), vec![], "{name}: {}", command.name);
                let open = model.palette().expect("open still");
                assert!(
                    open.error.is_some(),
                    "{name}: {} says nothing",
                    command.name
                );
            }
        }
    }
}

/// `rename` with nothing to rename, and `run again` on a running process,
/// are dim and say why.
#[test]
fn rename_and_run_again_say_why_they_cannot() {
    use mux_frontend_tui::logic::chrome::{can_run, command_of};
    let cases: [(Made, char, &str); 2] = [
        (at_the_root, 'l', "nothing in focus"),
        (world, 'r', "it is running"),
    ];
    for (made, c, said) in cases {
        let (model, _) = feed(made(), [prefix(), key(':')]);
        assert!(!can_run(&model, command_of(c).expect("a command")), "{c}");
        let mut model = model;
        while model.palette().expect("open").picked != Some(Entry::Command(c)) {
            model = feed(model, [code(KeyCode::Down)]).0;
        }
        let (model, _) = feed(model, [code(KeyCode::Enter)]);
        assert_eq!(model.palette().expect("open").error.as_deref(), Some(said));
    }
}

/// A click lands on the place the frame drew on its row, though the list
/// changed after that frame and before the click.
#[test]
fn a_click_runs_the_row_the_frame_drew() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    let _ = drawn(&model);
    let (model, effects) = feed(model, [Input::Drew]);
    assert!(effects.is_empty(), "a frame noted asks for nothing");
    let at = palette_entries(&model)
        .iter()
        .position(|e| *e == place("/g/old"))
        .expect("listed");
    let y = row_of(&model, &PaletteRow::Entry(at));
    let x = palette_rect(&model).x + 3;
    // Two sessions that come first move the rows down, before a frame.
    let (model, _) = feed(
        model,
        [
            session("/g/new", "new"),
            status("/g/new", "working"),
            session("/g/two", "two"),
            status("/g/two", "working"),
        ],
    );
    let (model, _) = {
        let at_y = palette_rows(&model)
            .into_iter()
            .find(|(row_y, _)| *row_y == y)
            .map(|(_, row)| row);
        let PaletteRow::Entry(now) = at_y.expect("a row there") else {
            panic!("no entry on that row now");
        };
        assert_ne!(
            palette_entries(&model)[now],
            place("/g/old"),
            "another row there"
        );
        (model, ())
    };
    let (model, _) = feed(model, [click(x, y)]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.focus(), Some(&p("/g/old")));
}

fn wheel(down: bool) -> Input {
    use crossterm::event::MouseEventKind::{ScrollDown, ScrollUp};
    Input::Mouse(MouseEvent {
        kind: if down { ScrollDown } else { ScrollUp },
        column: 50,
        row: 5,
        modifiers: KeyModifiers::NONE,
    })
}

/// The wheel moves a palette's pick down and up its rows, stopping at the
/// ends.
#[test]
fn the_wheel_moves_a_palettes_pick() {
    let (model, _) = feed(world(), [prefix(), key(':')]);
    let row = |model: &Model| picked_row(model, model.palette().expect("open"));
    assert_eq!(row(&model), Some(0));
    let (model, _) = feed(model, [wheel(true)]);
    assert_eq!(row(&model), Some(3));
    let (model, _) = feed(model, [wheel(false), wheel(false)]);
    assert_eq!(row(&model), Some(0), "stops at the top");
    let last = palette_entries(&model).len() - 1;
    let (model, _) = feed(model, (0..20).map(|_| wheel(true)));
    assert_eq!(row(&model), Some(last), "stops at the bottom");
}

/// A frontend showing `ab`, with sessions whose labels hold `sc` in each
/// way, the one that holds it least changed last.
fn ranked() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let mut inputs = vec![
        viewed(&["/a", "/d", "/r"]),
        project("/a", "ab"),
        project("/d", "dev"),
        project("/r", "research"),
        session("/d/s", "scratch"),
        session("/r/x", "x"),
        Input::Watched(Event::Live),
        Input::Heard(Heard::Live(Seq(1))),
    ];
    let mut at = 1;
    for (path, label) in [
        ("/a/scout", "scout"),
        ("/a/scan", "x-scan"),
        ("/a/disc", "disc"),
        ("/a/sxc", "sxc"),
        ("/d/s", "scratch"),
        ("/r/x", "x"),
    ] {
        inputs.push(session(path, label));
        inputs.push(Input::Tick(at));
        inputs.push(status(path, "working"));
        at += 1_000;
    }
    inputs.push(Input::Tick(at));
    feed(model, inputs).0
}

/// A filter ranks a label that starts with it first, then a word that
/// starts with it, then the letters together, then the letters apart;
/// the newest first within each. An empty filter keeps the newest first.
#[test]
fn a_filter_ranks_the_closest_first() {
    let (model, _) = feed(ranked(), [prefix(), key(' ')]);
    let all = palette_entries(&model);
    assert_eq!(all.first(), Some(&place("/r")), "{all:?}");
    let (model, _) = feed(model, typed("sc"));
    assert_eq!(
        palette_entries(&model),
        vec![
            place("/d/s"),
            place("/a/scout"),
            place("/a/scan"),
            place("/a/disc"),
            place("/r"),
            place("/r/x"),
            place("/a/sxc"),
        ]
    );
    // The pick is the first row again.
    let open = model.palette().expect("open");
    assert_eq!(open.picked, Some(place("/d/s")));
    // Commands rank so too, in the table's order within each: `end`
    // starts with `en`, `rename` holds it, the rest hold its letters apart.
    let (model, _) = feed(ranked(), [prefix(), key(':')]);
    let (model, _) = feed(model, typed("en"));
    let listed = palette_entries(&model);
    assert_eq!(
        listed[..2],
        [Entry::Command('e'), Entry::Command('l')],
        "{listed:?}"
    );
}

/// The box is 64 columns wide or the screen less 4, centred, in the top
/// third of the rows between the tab line and the foot.
#[test]
fn the_palette_is_64_wide_or_the_screen_less_4_in_the_top_third() {
    for cols in [30u16, 60, 67, 68, 69, 100, 200] {
        let size = TermSize { rows: 30, cols };
        let (model, _) = feed(world(), [Input::Resized(size), prefix(), key(' ')]);
        let rect = palette_rect(&model);
        assert_eq!(rect.width, (cols - 4).min(64), "{cols}");
        assert_eq!(rect.x, (cols - rect.width) / 2, "{cols}");
        let free = (size.rows - 2) - rect.height;
        assert_eq!(rect.y, 1 + free / 3, "{cols}");
    }
}

/// A project ranks by its newest session, and each session by its own
/// change.
#[test]
fn a_project_ranks_by_its_newest_session() {
    let (model, _) = feed(world(), [prefix(), key(' ')]);
    assert_eq!(
        palette_entries(&model),
        vec![
            place("/g"),
            place("/g/fa"),
            place("/r"),
            place("/r/lr"),
            place("/g/old"),
            place("/g/quiet"),
        ]
    );
}

/// Typing picks the first row again, wherever the pick was.
#[test]
fn typing_picks_the_first_row_again() {
    let (model, _) = feed(
        world(),
        [prefix(), key(' '), code(KeyCode::Down), code(KeyCode::Down)],
    );
    assert_eq!(picked_row(&model, model.palette().expect("open")), Some(2));
    let (model, _) = feed(model, [key('o')]);
    let open = model.palette().expect("open");
    assert_eq!(picked_row(&model, open), Some(0));
    assert_eq!(open.picked.as_ref(), palette_entries(&model).first());
}

/// Why Enter did nothing shows until the next key.
#[test]
fn the_error_clears_on_the_next_key() {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let inputs = [
        vec![prefix(), key(':')],
        typed("zoom"),
        vec![code(KeyCode::Enter)],
    ];
    let (model, _) = feed(model, inputs.concat());
    assert!(model.palette().expect("open").error.is_some());
    let (model, _) = feed(model, [code(KeyCode::Down)]);
    assert_eq!(model.palette().expect("open").error, None);
}
