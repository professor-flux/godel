//! The frontend's `draw`: snapshots of what the terminal shows.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux::View;
use mux_frontend_tui::{Held, Input, Model, PREFIX, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use wire::Path;
use workspaces::{Code, Command, Event, Output, Process, Size, Status};

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn changed(path: &str, argv: &[&str], status: Status) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        command: argv[1..]
            .iter()
            .fold(Command::new(argv[0]), |c, a| c.arg(*a)),
        status,
    }))
}

fn viewed(tabs: &[&str]) -> Input {
    let json = serde_json::json!({ "tabs": tabs });
    Input::Viewed(serde_json::from_value::<View>(json).expect("a view"))
}

fn screen(path: &str, rows: u16, cols: u16, text: &str) -> Input {
    let size = Size::new(rows, cols).expect("a size in bounds");
    Input::Output(p(path), Output::Screen(size, text.as_bytes().to_vec()))
}

fn bytes(path: &str, text: &str) -> Input {
    Input::Output(p(path), Output::Bytes(text.as_bytes().to_vec()))
}

fn resized(path: &str, rows: u16, cols: u16) -> Input {
    Input::Output(
        p(path),
        Output::Resized(Size::new(rows, cols).expect("a size in bounds")),
    )
}

fn key(c: char) -> Input {
    Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> Model {
    for input in inputs {
        model = step(model, input).0;
    }
    model
}

/// A frontend of view `main` on a terminal of `rows` x `cols`, showing `tabs`
/// with these processes in the tree.
fn showing(rows: u16, cols: u16, tabs: &[&str], procs: Vec<Input>) -> Model {
    let (model, _) = start("main", false, TermSize { rows, cols }).expect("a view starts");
    let mut inputs = vec![viewed(tabs)];
    inputs.extend(procs);
    inputs.push(Input::Watched(Event::Live));
    feed(model, inputs)
}

/// What the terminal shows, a row a line, and where its cursor is.
fn shown(model: &Model, rows: u16, cols: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    let cursor = terminal.get_cursor_position().expect("a cursor");
    format!("{}\ncursor: {},{}", terminal.backend(), cursor.x, cursor.y)
}

const RUNNING: Status = Status::Running;

#[test]
fn the_example_tab() {
    let model = showing(
        42,
        120,
        &["/proj", "/other"],
        vec![
            changed("/proj/agent", &["claude"], RUNNING),
            changed("/proj/agent/tests", &["cargo", "test"], RUNNING),
            changed("/proj/agent/shell", &["sh"], RUNNING),
            changed("/proj/docs", &["less", "design.md"], RUNNING),
        ],
    );
    let model = feed(
        model,
        [
            screen("/proj/agent", 40, 40, "agent: reading the design\r\n> _"),
            screen("/proj/agent/shell", 20, 20, "$ ls\r\nCargo.toml"),
            screen("/proj/agent/tests", 20, 20, "running 12 tests\r\ntest ok"),
            screen("/proj/docs", 40, 60, "# Design\r\n\r\nOne part at a time."),
        ],
    );
    insta::assert_snapshot!(shown(&model, 42, 120));
}

#[test]
fn the_prefix_menu() {
    let model = showing(24, 80, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let model = feed(model, [screen("/a", 22, 80, "$ "), Input::Key(PREFIX)]);
    insta::assert_snapshot!(shown(&model, 24, 80));
}

#[test]
fn the_end_confirmation() {
    let model = showing(
        24,
        80,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/a/b", &["sh"], RUNNING),
        ],
    );
    let model = feed(model, [Input::Key(PREFIX), key('e')]);
    insta::assert_snapshot!(shown(&model, 24, 80));
}

#[test]
fn the_pick_and_the_typed_line() {
    let model = showing(
        24,
        80,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/b", &["sh"], RUNNING),
        ],
    );
    let picking = feed(model, [Input::Key(PREFIX), key('s'), code(KeyCode::Down)]);
    insta::assert_snapshot!("pick", shown(&picking, 24, 80));
    let typing = feed(picking, [code(KeyCode::Enter), key('w'), key('x')]);
    insta::assert_snapshot!("line", shown(&typing, 24, 80));
}

#[test]
fn an_exited_and_a_saved_pane() {
    let model = showing(
        24,
        80,
        &["/"],
        vec![
            changed("/a", &["make", "all"], Status::Exited(Code::Exit(1))),
            changed("/b", &["claude", "--resume"], Status::Saved),
        ],
    );
    let model = feed(model, [screen("/a", 22, 40, "make: *** [all] Error 1")]);
    insta::assert_snapshot!(shown(&model, 24, 80));
}

#[test]
fn a_stale_pane_and_what_is_left_out() {
    let model = showing(
        24,
        40,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/b", &["sh"], RUNNING),
            changed("/c", &["sh"], RUNNING),
        ],
    );
    let model = feed(
        model,
        [
            screen("/a", 22, 40, "$ ls"),
            Input::Lost(Held::Attach(p("/a"))),
        ],
    );
    insta::assert_snapshot!(shown(&model, 24, 40));
}

/// A process `Resized` inside a 20x40 area draws padded, then cut; the copy
/// has the process's size each time.
#[test]
fn pane_follows_every_resize() {
    let model = showing(22, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let size = |model: &Model| model.pane(&p("/a")).expect("a pane").size();
    let fill = |n: u16| {
        (0..n)
            .map(|r| format!("row{r}"))
            .collect::<Vec<_>>()
            .join("\r\n")
    };

    let model = feed(model, [screen("/a", 20, 40, "")]);
    let model = feed(model, [resized("/a", 10, 30), bytes("/a", &fill(10))]);
    assert_eq!(size(&model), Size::new(10, 30));
    insta::assert_snapshot!("padded", shown(&model, 22, 40));

    let model = feed(
        model,
        [
            resized("/a", 30, 50),
            bytes("/a", &format!("\x1b[H\x1b[2J{}\x1b[1;45Hxyz", fill(30))),
        ],
    );
    assert_eq!(size(&model), Size::new(30, 50));
    insta::assert_snapshot!("cut", shown(&model, 22, 40));
}

/// A wide character cut by its pane's right edge draws as a blank, so the
/// next pane's first column shows its own cell.
#[test]
fn a_wide_character_at_the_edge_stays_in_its_pane() {
    let model = showing(
        6,
        40,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/b", &["sh"], RUNNING),
        ],
    );
    let model = feed(
        model,
        [
            screen("/a", 4, 30, "\x1b[1;20H\u{6f22}"),
            screen("/b", 4, 20, "b"),
        ],
    );
    insta::assert_snapshot!(shown(&model, 6, 40));
}

/// A pick or a typed line wider than a `u16` counts draws, cut at the edge.
#[test]
fn an_overlong_foot_line_draws() {
    let long = "x".repeat(70_000);
    let name = format!("/{long}");
    let model = showing(5, 20, &["/"], vec![changed(&name, &["sh"], RUNNING)]);
    let picking = feed(model, [Input::Key(PREFIX), key('o')]);
    let foot = |model: &Model| shown(model, 5, 20).lines().nth(4).map(str::to_owned);
    assert_eq!(foot(&picking).as_deref(), Some("\"open: [/]  /xxxxxxxx\""));
    let typing = feed(
        picking,
        [
            code(KeyCode::Esc),
            Input::Key(PREFIX),
            key('s'),
            code(KeyCode::Enter),
            Input::Paste(long),
        ],
    );
    assert_eq!(foot(&typing).as_deref(), Some("\"start in /: xxxxxxxx\""));
}
