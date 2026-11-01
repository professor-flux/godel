//! The frontend's `draw`: snapshots of what the terminal shows.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux::View;
use mux_frontend_tui::{Held, Input, Model, Op, PREFIX, Reply, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use wire::Path;
use workspaces::{Code, Command, Event, Folder, Kind, Output, Process, Size, Status};

fn opened() -> Folder {
    Folder::parse("/work").expect("a folder")
}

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
        kind: Kind::Plain,
        folder: Folder::parse("/work").expect("a folder"),
    }))
}

/// A session running `claude`.
fn session(path: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        command: Command::new("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: opened(),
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
    let (model, _) =
        start("main", false, TermSize { rows, cols }, opened()).expect("a view starts");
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
        &["/proj", "/"],
        vec![
            session("/proj"),
            changed("/proj/tests", &["cargo", "test"], RUNNING),
            changed("/proj/shell", &["sh"], RUNNING),
            changed("/proj/docs", &["less", "design.md"], RUNNING),
            changed("/board", &["sh"], RUNNING),
        ],
    );
    let model = feed(
        model,
        [
            screen("/proj", 40, 64, "agent: reading the design\r\n> _"),
            screen("/proj/shell", 13, 32, "$ ls\r\nCargo.toml"),
            screen("/proj/tests", 14, 32, "running 12 tests\r\ntest ok"),
            screen("/proj/docs", 13, 32, "# Design\r\n\r\nOne part at a time."),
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
fn the_typed_line() {
    let model = showing(
        24,
        80,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/b", &["sh"], RUNNING),
        ],
    );
    let typing = feed(model, [Input::Key(PREFIX), key('s'), key('w'), key('x')]);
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

/// A typed line wider than a `u16` counts draws, cut at the edge, the keys
/// winning the room.
#[test]
fn an_overlong_foot_line_draws() {
    let long = "x".repeat(70_000);
    let name = format!("/{long}");
    let model = showing(5, 20, &["/"], vec![changed(&name, &["sh"], RUNNING)]);
    let typing = feed(model, [Input::Key(PREFIX), key('s'), Input::Paste(long)]);
    let foot = shown(&typing, 5, 20);
    assert!(
        foot.lines()
            .nth(4)
            .is_some_and(|l| l.contains("Esc cancel")),
        "{foot}"
    );
}

fn buffer(model: &Model, rows: u16, cols: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

/// The text of row `y`.
fn row(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn the_foot_bar_is_always_drawn() {
    let model = || showing(24, 100, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let foot = |inputs: Vec<Input>| row(&buffer(&feed(model(), inputs), 24, 100), 23);
    assert!(foot(vec![]).contains("Ctrl+Space"));
    let keys = foot(vec![Input::Key(PREFIX)]);
    for word in ["a session", "s process", "p panel", "f fold", "c close"] {
        assert!(keys.contains(word), "{keys}");
    }
    for word in ["t tab", "n pane", "r run", "e end", "q quit"] {
        assert!(keys.contains(word), "{keys}");
    }
    let panel = foot(vec![Input::Key(PREFIX), key('p')]);
    assert!(
        panel.contains("Enter open") && panel.contains("Esc leave"),
        "{panel}"
    );
    assert!(foot(vec![Input::Key(PREFIX), key('s')]).contains("Esc cancel"));
    assert!(foot(vec![Input::Key(PREFIX), key('e')]).contains("y end"));
    let error = Input::Answer(Op::Close(p("/")), Reply::Failed("gone".into()));
    let failed = foot(vec![error]);
    assert!(
        failed.contains("gone") && failed.contains("Ctrl+Space"),
        "{failed}"
    );
}

#[test]
fn an_empty_tab_says_what_to_press() {
    let model = showing(24, 100, &["/"], vec![session("/api")]);
    let text = shown(&model, 24, 100);
    assert!(
        text.contains("a new session") && text.contains("s new process"),
        "{text}"
    );
    let model = showing(24, 100, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    assert!(!shown(&model, 24, 100).contains("a new session"));
}

#[test]
fn the_panel_shows_the_tree() {
    let procs = || {
        vec![
            changed("/board", &["sh"], RUNNING),
            session("/api"),
            changed("/api/tests", &["sh"], RUNNING),
        ]
    };
    let panel = |model: &Model| -> String {
        let buffer = buffer(model, 24, 100);
        (1..23)
            .map(|y| row(&buffer, y).chars().take(24).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let model = showing(24, 100, &["/"], procs());
    let text = panel(&model);
    for word in ["/", "board", "\u{25c6} api", "tests"] {
        assert!(text.contains(word), "{text}");
    }
    // `/api` is the row after `/`: folding it hides its process and keeps the fold.
    let folded = feed(
        model,
        [
            Input::Key(PREFIX),
            key('p'),
            code(KeyCode::Down),
            key(' '),
            code(KeyCode::Esc),
        ],
    );
    let text = panel(&folded);
    assert!(
        text.contains("\u{25c6} api") && !text.contains("tests"),
        "{text}"
    );
    let model = feed(folded, [changed("/api/more", &["sh"], RUNNING)]);
    assert!(!panel(&model).contains("more"));
    let hidden = feed(model, [Input::Key(PREFIX), key('f')]);
    assert!(!panel(&hidden).contains("api"));
}

/// A frontend drawing one process with an RGB cell.
fn themed() -> Model {
    let model = showing(24, 100, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    feed(model, [screen("/a", 22, 76, "\x1b[38;2;1;2;3mx")])
}

#[test]
fn chrome_uses_ansi_colours() {
    let inputs = [
        vec![],
        vec![Input::Key(PREFIX)],
        vec![Input::Key(PREFIX), key('p')],
        vec![Input::Key(PREFIX), key('s')],
        vec![Input::Key(PREFIX), key('e')],
    ];
    for inputs in inputs {
        let buffer = buffer(&feed(themed(), inputs), 24, 100);
        let chrome = (0..24u16)
            .flat_map(|y| (0..100u16).map(move |x| (x, y)))
            .filter(|(x, y)| *x < 24 || *y == 0 || *y == 23);
        for pos in chrome {
            let cell = &buffer[pos];
            for colour in [cell.fg, cell.bg] {
                assert!(
                    !matches!(colour, Color::Rgb(..) | Color::Indexed(16..)),
                    "{pos:?}: {colour:?}"
                );
            }
        }
    }
}

#[test]
fn process_cells_are_never_themed() {
    let buffer = buffer(&themed(), 24, 100);
    let cell = &buffer[(24, 1)];
    assert_eq!(cell.symbol(), "x");
    assert_eq!(cell.fg, Color::Rgb(1, 2, 3));
    assert_eq!(buffer[(25, 1)].fg, Color::Reset);
}

#[test]
fn a_narrow_terminal_draws() {
    for (rows, cols) in [
        (24, 24),
        (24, 10),
        (24, 1),
        (1, 80),
        (2, 30),
        (0, 80),
        (24, 0),
        (0, 0),
    ] {
        for procs in [vec![], vec![changed("/a", &["sh"], RUNNING)]] {
            let model = feed(showing(rows, cols, &["/"], procs), [Input::Key(PREFIX)]);
            buffer(&model, rows, cols);
        }
    }
}

#[test]
fn a_narrow_foot_bar_keeps_every_key() {
    let model = showing(24, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let model = feed(model, [Input::Key(PREFIX)]);
    let foot = row(&buffer(&model, 24, 40), 23);
    for key in ["a", "s", "p", "f", "c", "t", "n", "r", "e", "q"] {
        assert!(foot.split_whitespace().any(|w| w == key), "{foot}");
    }
}

#[test]
fn a_long_line_shows_its_end_and_a_confirm_its_count() {
    let model = showing(24, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let typed = feed(
        model,
        [
            Input::Key(PREFIX),
            key('s'),
            Input::Paste(format!("{}end", "x".repeat(60))),
        ],
    );
    assert!(row(&buffer(&typed, 24, 40), 23).contains("xend"));
    let model = showing(
        24,
        60,
        &["/"],
        vec![
            changed("/a", &["sh"], RUNNING),
            changed("/a/b", &["sh"], RUNNING),
            changed("/a/c", &["sh"], RUNNING),
        ],
    );
    let model = feed(model, [Input::Key(PREFIX), key('e')]);
    assert!(row(&buffer(&model, 24, 60), 23).contains("end /a and 2 below it?"));
}
