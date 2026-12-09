//! The frontend's `draw`: snapshots of what the terminal shows.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux::{Arrangement, Change, Float, Split, View, adopt, apply};
use mux_frontend_tui::{Held, Input, Model, Op, PREFIX, Reply, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use wire::Path;
use workspaces::{
    Code, Command, Event, Folder, Kind, Label, Output, Process, Project, Size, Status,
};

fn opened() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn changed(path: &str, argv: &[&str], status: Status) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: label_of(&p(path)),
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
        label: label_of(&p(path)),
        command: Command::new("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: opened(),
    }))
}

/// The project at `path`, labelled `label`.
fn project(path: &str, label: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: opened(),
    }))
}

fn viewed(tabs: &[&str]) -> Input {
    let json = serde_json::json!({ "tabs": tabs.iter().map(|t| serde_json::json!({"path": t})).collect::<Vec<_>>() });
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

fn click(column: u16, row: u16) -> Input {
    Input::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn the_example_tab() {
    let model = showing(
        42,
        120,
        &["/godel", "/"],
        vec![
            project("/godel", "godel"),
            session("/godel/proj"),
            changed("/godel/proj/tests", &["cargo", "test"], RUNNING),
            changed("/godel/proj/shell", &["sh"], RUNNING),
            changed("/godel/proj/docs", &["less", "design.md"], RUNNING),
            changed("/board", &["sh"], RUNNING),
        ],
    );
    let model = feed(
        model,
        [
            screen("/godel/proj", 40, 64, "agent: reading the design\r\n> _"),
            screen("/godel/proj/shell", 13, 32, "$ ls\r\nCargo.toml"),
            screen("/godel/proj/tests", 14, 32, "running 12 tests\r\ntest ok"),
            screen(
                "/godel/proj/docs",
                13,
                32,
                "# Design\r\n\r\nOne part at a time.",
            ),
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
            .is_some_and(|l| l.contains("Enter  ok") && l.contains("Esc")),
        "{foot}"
    );
}

/// A typed line of wide characters gives up its start by columns, so it and
/// its cursor stay off the keys.
#[test]
fn a_wide_typed_line_keeps_off_the_keys() {
    let model = || showing(24, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let wide = "\u{65e5}".repeat(20);
    let typing = feed(model(), [Input::Key(PREFIX), key('s'), Input::Paste(wide)]);
    // A label wider than its room gives way too: `rename abcdefghijklm: `.
    let long_label = feed(
        showing(
            24,
            40,
            &["/"],
            vec![changed("/abcdefghijklm", &["sh"], RUNNING)],
        ),
        [Input::Key(PREFIX), key('l')],
    );
    // A character with a variation selector is wider than its chars.
    let hearts = "\u{2764}\u{fe0f}".repeat(20);
    let emoji = feed(
        model(),
        [Input::Key(PREFIX), key('s'), Input::Paste(hearts)],
    );
    for model in [typing, long_label, emoji] {
        let mut terminal = Terminal::new(TestBackend::new(40, 24)).expect("a terminal");
        terminal.draw(|frame| draw(&model, frame)).expect("a draw");
        let cursor = terminal.get_cursor_position().expect("a cursor");
        let foot = row(terminal.backend().buffer(), 23);
        // Found by cells, not chars, since a wide character takes two.
        let buffer = terminal.backend().buffer();
        let keys = (0..40u16 - 5)
            .find(|x| {
                (0..5u16).all(|i| {
                    buffer[(x + i, 23)].symbol() == &"Enter"[usize::from(i)..=usize::from(i)]
                })
            })
            .expect("keys")
            - 1;
        assert!(
            cursor.x < keys,
            "{cursor:?} on the keys from {keys}: {foot:?}"
        );
    }
}

/// A typed line that fills its room leaves the start of its label, so the
/// foot still says what it asks.
#[test]
fn a_long_typed_line_keeps_the_start_of_its_label() {
    let model = showing(24, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let path = "/home/someone/Work/projects/godel".to_string();
    let typing = feed(model, [Input::Key(PREFIX), key('s'), Input::Paste(path)]);
    let foot = row(&buffer(&typing, 24, 40), 23);
    assert!(foot.starts_with("start \u{2026}"), "{foot:?}");
    assert!(foot.contains("godel"), "{foot:?}");
}

/// A label the typed line cuts ends in an ellipsis, also where the cut falls
/// on a wide character.
#[test]
fn a_cut_label_ends_in_an_ellipsis() {
    let names = [
        "abcdefghijkl",
        "\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}",
    ];
    for (name, cols) in names
        .into_iter()
        .flat_map(|n| (36..=46).map(move |c| (n, c)))
    {
        let at = format!("/{name}");
        let model = showing(24, cols, &["/"], vec![changed(&at, &["sh"], RUNNING)]);
        let model = feed(model, [Input::Key(PREFIX), key('l')]);
        assert!(model.error().is_none(), "{name}");
        let foot = row(&buffer(&model, 24, cols), 23);
        assert!(foot.contains('\u{2026}'), "{name} at {cols}: {foot:?}");
    }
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
    let model = || showing(24, 160, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let foot = |inputs: Vec<Input>| row(&buffer(&feed(model(), inputs), 24, 160), 23);
    assert!(foot(vec![]).contains("Ctrl+Space"));
    // The menu's keys are on the guide above; the foot says how to leave.
    assert!(foot(vec![Input::Key(PREFIX)]).contains("Esc  cancel"));
    let panel = foot(vec![Input::Key(PREFIX), key('p')]);
    assert!(
        panel.contains("Enter  open")
            && panel.contains("l  rename")
            && panel.contains("Esc  leave"),
        "{panel}"
    );
    assert!(foot(vec![Input::Key(PREFIX), key('s')]).contains("Esc  cancel"));
    assert!(foot(vec![Input::Key(PREFIX), key('e')]).contains("y  end"));
    assert!(foot(vec![Input::Key(PREFIX), key('m')]).contains("Esc  done"));
    let hiding = vec![Input::Key(PREFIX), key('m'), key('h'), key('d')];
    assert!(foot(hiding).contains("Esc  done"));
    let error = Input::Answer(Op::Close(p("/")), Reply::Failed("gone".into()));
    let failed = foot(vec![error]);
    assert!(
        failed.contains("gone") && failed.contains("Ctrl+Space"),
        "{failed}"
    );
}

#[test]
fn an_empty_tab_too_small_for_the_card_says_what_to_press() {
    // `/` asks for a project, and a project's tab for a session in it; a
    // view under 30 by 7 has no room for the card.
    for (rows, cols) in [(24, 53), (8, 100)] {
        let model = showing(rows, cols, &["/"], vec![]);
        let text = shown(&model, rows, cols);
        assert!(text.contains("Ctrl+Space, then w: new proj"), "{text}");
        let model = showing(rows, cols, &["/g"], vec![project("/g", "godel")]);
        let text = shown(&model, rows, cols);
        assert!(text.contains("Ctrl+Space, then a: new sess"), "{text}");
        assert!(!text.contains("no sessions here yet"), "{text}");
        // With projects made, `/` offers to find one, as its card does.
        let model = showing(rows, cols, &["/"], vec![project("/g", "godel")]);
        let text = shown(&model, rows, cols);
        assert!(text.contains("Ctrl+Space, then Space: f"), "{text}");
        assert!(!text.contains("then w"), "{text}");
    }
    let model = showing(24, 100, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let text = shown(&model, 24, 100);
    assert!(!text.contains("then w") && !text.contains("no projects yet"));
}

#[test]
fn an_empty_project_shows_the_card() {
    let model = showing(24, 100, &["/g"], vec![project("/g", "godel")]);
    let text = shown(&model, 24, 100);
    assert!(text.contains(" no sessions here yet "), "{text}");
    for line in ["new session", "Ctrl+Space a", "new project", "Ctrl+Space w"] {
        assert!(text.contains(line), "{line}: {text}");
    }
    assert!(text.contains("Ctrl+Space Space"), "{text}");
    insta::assert_snapshot!(text);
}

#[test]
fn the_root_card_offers_a_project() {
    let model = showing(24, 100, &["/"], vec![]);
    let text = shown(&model, 24, 100);
    assert!(text.contains(" no projects yet "), "{text}");
    assert!(text.contains("new project") && text.contains("Ctrl+Space w"));
    assert!(text.contains("find") && text.contains("Ctrl+Space Space"));
    assert!(!text.contains("new session"), "{text}");
    let lines = mux_frontend_tui::logic::chrome::card_lines(&model);
    let keys: Vec<char> = lines.iter().map(|(_, key)| *key).collect();
    assert_eq!(keys, ['w', ' ']);
}

/// With projects made, the root's card says nothing is here yet and
/// offers to find one first.
#[test]
fn the_root_card_with_projects_offers_find_first() {
    let model = showing(24, 100, &["/"], vec![project("/g", "godel")]);
    let text = shown(&model, 24, 100);
    assert!(text.contains(" nothing here yet "), "{text}");
    assert!(!text.contains("no projects yet"), "{text}");
    let lines = mux_frontend_tui::logic::chrome::card_lines(&model);
    let keys: Vec<char> = lines.iter().map(|(_, key)| *key).collect();
    assert_eq!(keys, [' ', 'w']);
}

/// The inbox screen lies over an empty tab's card: a click where a card
/// line would be does nothing, and the inbox stays open.
#[test]
fn a_click_on_the_inbox_over_a_card_does_nothing() {
    use mux_frontend_tui::logic::chrome::{Spot, card_lines, card_rect, spot};
    let model = showing(24, 100, &["/g"], vec![project("/g", "godel")]);
    let rect = card_rect(&model);
    let lines = card_lines(&model);
    assert!(!lines.is_empty(), "the card is there under the inbox");
    let model = feed(model, [Input::Key(PREFIX), key('i')]);
    assert!(model.inbox_shown());
    for (y, _) in &lines {
        assert_eq!(spot(&model, rect.x + 3, *y), Spot::Nothing);
    }
    let (y, _) = lines[0];
    let model = feed(model, [click(rect.x + 3, y)]);
    assert!(model.inbox_shown(), "{:?}", model.mode());
    assert!(model.form().is_none());
}

#[test]
fn a_click_on_a_card_line_runs_it() {
    use mux_frontend_tui::logic::chrome::{Spot, card_lines, card_rect, spot};
    let model = showing(24, 100, &["/g"], vec![project("/g", "godel")]);
    let rect = card_rect(&model);
    // Centred in the view.
    let area = model.area();
    let (before, after) = (rect.x - area.col, area.col + area.cols.get() - rect.right());
    assert!(before.abs_diff(after) <= 1, "{before} and {after}");
    let lines = card_lines(&model);
    let keys: Vec<char> = lines.iter().map(|(_, key)| *key).collect();
    assert_eq!(keys, ['a', 'w', ' ']);
    for (y, key) in lines {
        assert_eq!(spot(&model, rect.x + 3, y), Spot::Card(key));
    }
    let (y, _) = card_lines(&model)[0];
    let model = feed(model, [click(rect.x + 3, y)]);
    assert!(model.form().is_some(), "new session: {:?}", model.mode());
    let model = showing(24, 100, &["/g"], vec![project("/g", "godel")]);
    let (y, _) = card_lines(&model)[2];
    let model = feed(model, [click(rect.x + 3, y)]);
    assert!(model.palette().is_some(), "find: {:?}", model.mode());
}

/// The guide, drawn over the card on a short terminal, takes the clicks on
/// it; and with any box over the view, the card takes none. Sampled at the
/// smallest terminals, either side of the card's least view, 30 by 7, which
/// a terminal of 9 by 54 gives, and a few larger.
#[test]
fn the_guide_and_every_box_lie_over_the_card() {
    use mux_frontend_tui::logic::chrome::{Spot, card_lines, card_rect, guide_items, spot};
    let card_at = |rows, cols| card_rect(&showing(rows, cols, &["/"], vec![]));
    assert!(!card_at(9, 54).is_empty(), "the least terminal with a card");
    assert!(card_at(8, 54).is_empty() && card_at(9, 53).is_empty());
    let mut overlapped = 0;
    let sizes = [1, 2, 8, 9, 10, 12, 16, 24]
        .into_iter()
        .flat_map(|r| [1, 2, 53, 54, 72, 100, 140].map(move |c| (r, c)));
    for (rows, cols) in sizes {
        for tab in ["/", "/g"] {
            let empty = showing(rows, cols, &[tab], vec![project("/g", "godel")]);
            let card = card_rect(&empty);
            let model = feed(empty, [Input::Key(PREFIX)]);
            for (cell, key) in guide_items(&model) {
                for x in cell.x..cell.right() {
                    let at = ratatui::layout::Position::new(x, cell.y);
                    overlapped += usize::from(card.contains(at));
                    let is = spot(&model, x, cell.y);
                    assert_eq!(
                        is,
                        Spot::Guide(key),
                        "{rows}x{cols} {tab} at {x},{}",
                        cell.y
                    );
                }
            }
            for open in [key(' '), key(':'), key('?'), key('w')] {
                let empty = showing(rows, cols, &[tab], vec![project("/g", "godel")]);
                let lines = card_lines(&empty);
                let card = card_rect(&empty);
                let model = feed(empty, [Input::Key(PREFIX), open]);
                for (y, _) in &lines {
                    for x in card.x..card.right() {
                        let is = spot(&model, x, *y);
                        assert!(
                            !matches!(is, Spot::Card(_)),
                            "{rows}x{cols} at {x},{y}: {is:?}"
                        );
                    }
                }
            }
        }
    }
    assert!(
        overlapped > 0,
        "some terminal draws the guide over the card"
    );
}

/// While a line or a confirmation waits, a click on the card does nothing.
#[test]
fn a_card_line_keeps_to_what_waits() {
    use mux_frontend_tui::logic::chrome::{Spot, card_lines, spot};
    use mux_frontend_tui::{Field, Mode};
    let empty = || showing(24, 100, &["/g"], vec![project("/g", "godel")]);
    let line = |model: &Model| {
        let (y, key) = card_lines(model)[0];
        let x = (0..100)
            .find(|x| spot(model, *x, y) == Spot::Card(key))
            .expect("a card line");
        (x, y)
    };
    // A line for a new process.
    let model = feed(empty(), [Input::Key(PREFIX), key('s')]);
    let (x, y) = line(&empty());
    let model = feed(model, [click(x, y)]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Process(p("/g")), String::new())
    );
    // A confirmation of an end, asked from the panel.
    let model = feed(empty(), [Input::Key(PREFIX), key('p'), key('e')]);
    assert!(
        matches!(model.mode(), Mode::Confirm(_)),
        "{:?}",
        model.mode()
    );
    let model = feed(model, [click(x, y)]);
    assert!(
        matches!(model.mode(), Mode::Confirm(_)),
        "{:?}",
        model.mode()
    );
}

/// On a terminal under 5 rows a box covers the foot row, and a press on
/// it stays in the box.
#[test]
fn a_press_on_a_box_over_the_foot_row_stays_in_it() {
    use mux_frontend_tui::logic::chrome::{Spot, help_rect, palette_rect, spot};
    for rows in 1..=4u16 {
        let model = showing(rows, 60, &["/g"], vec![project("/g", "godel")]);
        let model = feed(model, [Input::Key(PREFIX), key('?')]);
        let rect = help_rect(&model);
        assert_eq!(rect.bottom(), rows, "{rows}: {rect:?}");
        assert_eq!(spot(&model, rect.x + 1, rows - 1), Spot::HelpBox, "{rows}");
        let model = feed(model, [click(rect.x + 1, rows - 1)]);
        assert!(matches!(model.mode(), mux_frontend_tui::Mode::Help { .. }));
        let model = showing(rows, 60, &["/g"], vec![project("/g", "godel")]);
        let model = feed(model, [Input::Key(PREFIX), key(' ')]);
        let rect = palette_rect(&model);
        if rect.bottom() == rows {
            let is = spot(&model, rect.x + 1, rows - 1);
            assert!(
                matches!(is, Spot::PaletteBox | Spot::Palette(_)),
                "{rows}: {is:?}"
            );
        }
    }
}

#[test]
fn the_panel_shows_the_tree() {
    // Ids that sort against the labels, so the order seen is the labels'.
    let procs = || {
        vec![
            changed("/b1", &["sh"], RUNNING),
            project("/g", "godel"),
            project("/a", "web"),
            session("/g/k2"),
            changed("/g/k2/t1", &["sh"], RUNNING),
            session("/g/k1"),
            session("/old"),
        ]
    };
    let panel = |model: &Model| -> Vec<String> {
        let buffer = buffer(model, 24, 100);
        (1..23)
            .map(|y| row(&buffer, y).chars().take(23).collect::<String>())
            .map(|line| line.trim_end().to_string())
            .filter(|line| !line.is_empty())
            .collect()
    };
    let model = showing(24, 100, &["/"], procs());
    assert_eq!(
        panel(&model),
        [
            "\u{25be} /",
            "    b1",
            "\u{25be} godel",
            "    \u{25c6} k1",
            "  \u{25be} \u{25c6} k2",
            "      t1",
            "  web",
            "older",
            "  \u{25c6} old",
        ]
    );
    // `k2` is the fifth row: folding it hides its process and keeps the fold.
    let mut keys = vec![Input::Key(PREFIX), key('p')];
    keys.extend((0..4).map(|_| code(KeyCode::Down)));
    keys.extend([key(' '), code(KeyCode::Esc)]);
    let folded = feed(model, keys);
    let text = panel(&folded).join("\n");
    assert!(
        text.contains("\u{25b8} \u{25c6} k2") && !text.contains("t1"),
        "{text}"
    );
    let model = feed(folded, [changed("/g/k2/more", &["sh"], RUNNING)]);
    assert!(!panel(&model).join("\n").contains("more"));
    let hidden = feed(model, [Input::Key(PREFIX), key('f')]);
    assert!(!panel(&hidden).join("\n").contains("godel"));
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
        vec![Input::Key(PREFIX), key('m')],
    ];
    for inputs in inputs {
        let buffer = buffer(&feed(themed(), inputs), 24, 100);
        let chrome = (0..24u16)
            .flat_map(|y| (0..100u16).map(move |x| (x, y)))
            .filter(|(x, y)| *x < 24 || *y == 0 || *y == 23);
        for pos in chrome {
            assert_ansi(&buffer, pos);
        }
    }

    // A border takes nothing of the themed, reversed tile under it.
    let buffer = buffer(&themed_tile_under_a_float(), 14, 60);
    let mut borders = 0;
    for pos in (0..14u16).flat_map(|y| (0..60u16).map(move |x| (x, y))) {
        if "\u{250c}\u{2510}\u{2514}\u{2518}\u{2500}\u{2502}".contains(buffer[pos].symbol()) {
            assert_ansi(&buffer, pos);
            assert_eq!(buffer[pos].bg, Color::Reset, "{pos:?}");
            assert_eq!(buffer[pos].modifier, Modifier::empty(), "{pos:?}");
            borders += 1;
        }
    }
    assert_eq!(borders, (4 + 14) * 2 + 4);
}

/// `/b` floating over `/a`, whose every cell has an RGB background and is
/// reversed.
fn themed_tile_under_a_float() -> Model {
    let tile = format!("\x1b[7;48;2;1;2;3m{}", "x".repeat(12 * 60));
    over_a_tile(
        14,
        60,
        floating("/b", 2, 4, 4, 14),
        screen("/a", 12, 60, &tile),
        screen("/b", 4, 14, "b"),
    )
}

fn assert_ansi(buffer: &Buffer, pos: (u16, u16)) {
    let cell = &buffer[pos];
    for colour in [cell.fg, cell.bg] {
        assert!(
            !matches!(colour, Color::Rgb(..) | Color::Indexed(16..)),
            "{pos:?}: {colour:?}"
        );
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
    let model = showing(24, 42, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let model = feed(model, [Input::Key(PREFIX)]);
    let foot = row(&buffer(&model, 24, 42), 23);
    for key in ["a", "s", "p", "f", "c", "t", "n", "m", "r", "e", "i", "q"] {
        assert!(foot.split_whitespace().any(|w| w == key), "{foot}");
    }
}

/// The foot on a terminal of `cols`: what the mode says at the left, cut by
/// `keys` at the right.
fn whole_foot(cols: usize, left: &str, keys: &str) -> String {
    let room = cols - keys.chars().count();
    format!("{left:<room$.room$}{keys}")
}

/// The work foot leaves whole items from the right: at 65 columns every
/// one shows, at 64 the last leaves with its words.
#[test]
fn the_whole_work_foot_fits_65_columns() {
    let foot = |cols: u16| {
        let model = showing(24, cols, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
        row(&buffer(&model, 24, cols), 23)
    };
    let whole = foot(65);
    assert_eq!(
        whole,
        " Ctrl+Space  menu  a  session  Space  find  :  commands  ?  keys "
    );
    let cut = foot(64);
    assert_eq!(
        cut.trim_end(),
        " Ctrl+Space  menu  a  session  Space  find  :  commands"
    );
}

#[test]
fn the_widest_foot_fits_42_columns() {
    let foot = |cols: u16, inputs: Vec<Input>| {
        let model = showing(24, cols, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
        row(&buffer(&feed(model, inputs), 24, cols), 23)
    };
    let prefix = || vec![Input::Key(PREFIX)];
    let then = |c: char| vec![Input::Key(PREFIX), key(c)];
    // Each mode's keys alone, at their own width; the prefix's, where the
    // guide does not fit, are the widest.
    for (inputs, keys, cols) in [
        (prefix(), " a w s Space j i t n p z m r l e f c : ? q", 42),
        (then('i'), " \u{2191}\u{2193} 1-9 / d Enter r Esc", 23),
        (then('p'), " \u{2191}\u{2193} Enter Space l e Esc", 23),
        (then('m'), " arrows h f r d Esc", 19),
        (
            vec![Input::Key(PREFIX), key('m'), key('r')],
            " arrows Enter Esc",
            17,
        ),
    ] {
        assert!(cols <= 42);
        // Every key placed within the columns, not cut by the edge.
        let model = feed(
            showing(24, cols, &["/"], vec![changed("/a", &["sh"], RUNNING)]),
            inputs.clone(),
        );
        let placed = mux_frontend_tui::logic::chrome::foot(&model, cols);
        let end = placed.last().map_or(0, |p| p.x + p.width);
        assert!(end <= cols, "{keys}: {end} columns");
        let width = usize::from(cols);
        assert_eq!(foot(cols, inputs.clone()), format!("{keys:<width$}"));
        assert_eq!(foot(cols + 1, inputs), format!("{keys:<0$}", width + 1));
    }
    for (inputs, left, keys) in [
        (then('s'), "start in /: ", " Enter  ok  Esc"),
        (then('e'), "end a? ", " y  end  other"),
    ] {
        assert_eq!(foot(22, inputs.clone()), whole_foot(22, left, keys));
        assert_eq!(foot(23, inputs), whole_foot(23, left, keys));
    }
    assert_eq!(foot(26, vec![]), format!("{:<26}", " Ctrl+Space  menu"));
    assert_eq!(foot(29, prefix()), " a w s Space j i t n p z m r ");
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
    assert!(row(&buffer(&typed, 24, 44), 23).contains("xend"));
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
    assert!(row(&buffer(&model, 24, 60), 23).contains("end a and 2 below it?"));
}

/// A frontend on a terminal of `rows` x `cols`, showing `/` arranged by
/// `arrangement`, with these processes in the tree.
fn showing_arranged(rows: u16, cols: u16, arrangement: Arrangement, procs: Vec<Input>) -> Model {
    let root = Path::root();
    let view = apply(&View::empty(), &root, &Change::Open(root.clone())).expect("opens");
    let change = Change::Arrange(root.clone(), Some(arrangement));
    let view = apply(&view, &root, &change).expect("arranges");
    let (model, _) =
        start("main", false, TermSize { rows, cols }, opened()).expect("a view starts");
    let mut inputs = vec![Input::Viewed(view)];
    inputs.extend(procs);
    inputs.push(Input::Watched(Event::Live));
    feed(model, inputs)
}

#[test]
fn m_enters_arrange_and_the_foot_shows_its_keys() {
    let procs = vec![
        changed("/a", &["sh"], RUNNING),
        changed("/b", &["sh"], RUNNING),
    ];
    let model = feed(
        showing(24, 120, &["/"], procs),
        [
            screen("/a", 22, 48, "$ "),
            screen("/b", 22, 48, "$ "),
            Input::Key(PREFIX),
            key('m'),
        ],
    );
    let foot = row(&buffer(&model, 24, 120), 23);
    for words in [
        "arrows  move it",
        "h  hide it",
        "f  float it, or tile it again",
        "d  this tab back to its default",
        "Esc  done",
    ] {
        assert!(foot.contains(words), "{foot}");
    }
    insta::assert_snapshot!("arrange_mode", shown(&model, 24, 120));
}

/// Words go to the leading keys that fit, and the rest stay as keys, in order.
#[test]
fn a_foot_keeps_its_words_for_the_keys_that_fit() {
    let foot = |inputs: Vec<Input>| {
        let model = showing(9, 80, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
        row(&buffer(&feed(model, inputs), 9, 80), 8)
    };
    // Too short a terminal for the guide: the menu's keys are at the foot.
    assert_eq!(
        foot(vec![Input::Key(PREFIX)]).trim(),
        "a  session  w  project  s  process  Space  find  j i t n p z m r l e f c : ? q"
    );
    assert_eq!(
        foot(vec![Input::Key(PREFIX), key('m')]).trim(),
        "arrows  move it  h  hide it  f  float it, or tile it again  r  resize it  d Esc"
    );
}

/// An error outranks the words, and is cut only as far as the keys alone need.
#[test]
fn an_error_outranks_the_foots_words() {
    let foot = |cols: u16| {
        let model = showing(24, cols, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
        let refused = Reply::Refused("BadArrangement".into());
        let inputs = [
            Input::Key(PREFIX),
            key('m'),
            Input::Answer(Op::Arrange(Path::root(), None), refused),
        ];
        row(&buffer(&feed(model, inputs), 24, cols), 23)
    };
    let error = "arrange / was refused: BadArrangement";
    let wide = foot(80);
    assert!(wide.starts_with(error), "{wide}");
    assert!(
        wide.ends_with(" arrows  move it  h  hide it  f r d Esc"),
        "{wide}"
    );
    let narrow = foot(40);
    assert!(narrow.starts_with(&error[..21]), "{narrow}");
    assert!(narrow.ends_with(" arrows h f r d Esc"), "{narrow}");
}

#[test]
fn a_narrow_arrange_foot_keeps_every_key() {
    let model = showing(24, 40, &["/"], vec![changed("/a", &["sh"], RUNNING)]);
    let model = feed(model, [Input::Key(PREFIX), key('m')]);
    let foot = row(&buffer(&model, 24, 40), 23);
    for key in ["arrows", "h", "f", "r", "d", "Esc"] {
        assert!(foot.split_whitespace().any(|w| w == key), "{foot}");
    }
}

#[test]
fn an_all_hidden_tab_says_how_to_bring_one_back() {
    let all = Arrangement {
        hidden: vec![p("/a"), p("/b"), p("/gone")],
        ..Arrangement::default()
    };
    let procs = vec![
        changed("/a", &["sh"], RUNNING),
        changed("/b", &["sh"], RUNNING),
    ];
    let model = showing_arranged(24, 100, all, procs);
    let text = shown(&model, 24, 100);
    assert!(text.contains("2 hidden: click one in the panel"), "{text}");
    assert!(!text.contains("then a"), "{text}");
    let folded = feed(model, [Input::Key(PREFIX), key('f')]);
    assert_eq!(folded.panel_width(), 0);
    let text = shown(&folded, 24, 100);
    assert!(
        text.contains("2 hidden: press Ctrl+Space, then p"),
        "{text}"
    );
}

#[test]
fn a_hidden_row_is_quiet() {
    let hiding = Arrangement {
        hidden: vec![p("/board")],
        ..adopt(&Path::root(), None, &named(&[p("/a")]))
    };
    let procs = vec![
        changed("/a", &["sh"], RUNNING),
        changed("/board", &["sh"], RUNNING),
    ];
    let buffer = buffer(&showing_arranged(24, 100, hiding, procs), 24, 100);
    let fg = |name: &str| {
        let (x, y) = (1..23)
            .find_map(|y| Some((row(&buffer, y).find(name)?, y)))
            .expect("a row");
        buffer[(u16::try_from(x).expect("in the panel"), y)].fg
    };
    assert_eq!(fg("board"), Color::DarkGray);
    assert_eq!(fg("a "), Color::Reset);
}

/// A float of `path` at this offset, of this size.
fn floating(path: &str, row: u16, col: u16, rows: u16, cols: u16) -> Float {
    Float {
        path: p(path),
        row,
        col,
        rows: rows.try_into().expect("rows"),
        cols: cols.try_into().expect("cols"),
    }
}

/// A frontend with no panel showing `/a` tiled and in focus, and `/b` floating
/// by `float`, each process with this screen.
fn over_a_tile(rows: u16, cols: u16, float: Float, a: Input, b: Input) -> Model {
    let arrangement = Arrangement {
        tiled: Some(Split::Pane(p("/a"))),
        floating: vec![float],
        hidden: vec![],
    };
    let procs = ["/a", "/b"].map(|path| changed(path, &["sh"], RUNNING));
    let model = showing_arranged(rows, cols, arrangement, procs.to_vec());
    feed(model, [Input::Key(PREFIX), key('f'), a, b])
}

#[test]
fn the_focused_float_draws_on_top() {
    let arrangement = Arrangement {
        tiled: Some(Split::Pane(p("/c"))),
        floating: vec![floating("/a", 2, 4, 4, 14), floating("/b", 4, 10, 4, 14)],
        hidden: vec![],
    };
    let procs = ["/a", "/b", "/c"].map(|path| changed(path, &["sh"], RUNNING));
    let model = feed(
        showing_arranged(14, 60, arrangement, procs.to_vec()),
        [
            Input::Key(PREFIX),
            key('f'),
            screen("/a", 4, 14, &"a".repeat(4 * 14)),
            screen("/b", 4, 14, &"b".repeat(4 * 14)),
            screen("/c", 12, 60, &"c".repeat(12 * 60)),
        ],
    );
    assert_eq!(model.focus(), Some(&p("/a")));
    insta::assert_snapshot!("floating", shown(&model, 14, 60));
    let buffer = buffer(&model, 14, 60);
    // `/b`'s border stops at `/a`'s, which is whole and the accent.
    assert_eq!(buffer[(9, 5)].symbol(), "a");
    assert_eq!(buffer[(18, 5)].fg, Color::Cyan);
    assert_eq!(buffer[(24, 6)].fg, Color::DarkGray);
}

#[test]
fn a_tiled_focus_stays_under_the_floats() {
    let model = over_a_tile(
        14,
        60,
        floating("/b", 2, 4, 4, 14),
        screen("/a", 12, 60, &"a".repeat(12 * 60)),
        screen("/b", 4, 14, "b"),
    );
    assert_eq!(model.focus(), Some(&p("/a")));
    let buffer = buffer(&model, 14, 60);
    assert_eq!(buffer[(3, 2)].symbol(), "\u{250c}");
    assert_eq!(buffer[(3, 2)].fg, Color::DarkGray);
    assert_eq!(buffer[(4, 3)].symbol(), "b");
}

/// Where the terminal shows a cursor, if it shows one.
fn cursor_shown(model: &Model, rows: u16, cols: u16) -> Option<(u16, u16)> {
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    let backend = terminal.backend();
    let at = backend.cursor_position();
    backend.cursor_visible().then_some((at.x, at.y))
}

#[test]
fn a_tiled_focus_loses_its_cursor_under_a_float() {
    // `/a`'s pane starts at screen row 1; the float's frame is the screen's
    // rows 2 to 7 and columns 3 to 18.
    let cursor_at = |row: u16, col: u16| {
        let model = over_a_tile(
            14,
            60,
            floating("/b", 2, 4, 4, 14),
            screen("/a", 12, 60, &format!("\x1b[{row};{col}H")),
            screen("/b", 4, 14, "b"),
        );
        assert_eq!(model.focus(), Some(&p("/a")));
        cursor_shown(&model, 14, 60)
    };
    // One-based rows and columns of `/a`'s screen: the inside and the corners.
    for (row, col) in [(4, 8), (2, 4), (2, 19), (7, 4), (7, 19)] {
        assert_eq!(cursor_at(row, col), None, "{row},{col}");
    }
    // Just past each side.
    for (row, col) in [(1, 4), (8, 4), (4, 3), (4, 20)] {
        assert_eq!(cursor_at(row, col), Some((col - 1, row)), "{row},{col}");
    }
}

#[test]
fn a_focused_float_keeps_its_cursor() {
    let arrangement = Arrangement {
        tiled: Some(Split::Pane(p("/z"))),
        floating: vec![floating("/b", 2, 4, 4, 14)],
        hidden: vec![],
    };
    let procs = ["/b", "/z"].map(|path| changed(path, &["sh"], RUNNING));
    let model = feed(
        showing_arranged(14, 60, arrangement, procs.to_vec()),
        [
            Input::Key(PREFIX),
            key('f'),
            screen("/b", 4, 14, "x"),
            screen("/z", 12, 60, ""),
        ],
    );
    assert_eq!(model.focus(), Some(&p("/b")));
    assert_eq!(cursor_shown(&model, 14, 60), Some((5, 3)));
}

#[test]
fn a_float_takes_no_attribute_from_the_tile_under_it() {
    let tile = format!("\x1b[1;2;3;4;7m{}", "x".repeat(12 * 60));
    let model = over_a_tile(
        14,
        60,
        floating("/b", 2, 4, 4, 14),
        screen("/a", 12, 60, &tile),
        screen("/b", 4, 14, "b"),
    );
    let buffer = buffer(&model, 14, 60);
    assert!(buffer[(0, 1)].modifier.contains(Modifier::REVERSED));
    for pos in [(4, 3), (5, 3), (17, 6)] {
        assert_eq!(buffer[pos].modifier, Modifier::empty(), "{pos:?}");
    }
}

#[test]
fn a_float_takes_no_attribute_from_the_float_under_it() {
    let arrangement = Arrangement {
        tiled: Some(Split::Pane(p("/c"))),
        floating: vec![floating("/a", 2, 4, 4, 14), floating("/b", 4, 10, 4, 14)],
        hidden: vec![],
    };
    let procs = ["/a", "/b", "/c"].map(|path| changed(path, &["sh"], RUNNING));
    let lower = format!("\x1b[7m{}", "b".repeat(4 * 14));
    let model = feed(
        showing_arranged(14, 60, arrangement, procs.to_vec()),
        [
            Input::Key(PREFIX),
            key('f'),
            screen("/a", 4, 14, &"a".repeat(4 * 14)),
            screen("/b", 4, 14, &lower),
            screen("/c", 12, 60, "c"),
        ],
    );
    assert_eq!(model.focus(), Some(&p("/a")));
    let buffer = buffer(&model, 14, 60);
    assert!(buffer[(20, 6)].modifier.contains(Modifier::REVERSED));
    assert_eq!(buffer[(10, 5)].symbol(), "a");
    assert_eq!(buffer[(10, 5)].modifier, Modifier::empty());
}

/// A wide character beside a float's left edge would spill onto its border,
/// and one under its right edge would leave no cell drawn beside it.
#[test]
fn a_float_cuts_the_wide_characters_under_its_edges() {
    let model = over_a_tile(
        14,
        60,
        floating("/b", 2, 4, 2, 6),
        screen("/a", 12, 60, "\r\n\x1b[3G\u{6f22}\x1b[11G\u{6f22}"),
        screen("/b", 2, 6, "b"),
    );
    let buffer = buffer(&model, 14, 60);
    assert_eq!(buffer[(2, 2)].symbol(), " ");
    assert_eq!(buffer[(3, 2)].symbol(), "\u{250c}");
    assert_eq!(buffer[(10, 2)].symbol(), "\u{2510}");
    assert_eq!(buffer[(11, 2)].symbol(), " ");
}

#[test]
fn a_float_on_any_small_terminal_draws() {
    for rows in 1..8 {
        for cols in 1..8 {
            let model = over_a_tile(
                rows,
                cols,
                floating("/b", 40, 40, 30, 30),
                screen("/a", 1, 1, "a"),
                screen("/b", 1, 1, "b"),
            );
            shown(&model, rows, cols);
        }
    }
}

/// `paths` labelled by their last segment, as the tree names them.
fn named(paths: &[Path]) -> mux::Ordered {
    mux::Ordered::by_label(paths.iter().map(|path| {
        let name = path.segments().last().map_or("/", |s| s.as_str());
        (path.clone(), name.to_string())
    }))
}

/// The label a test gives the node at `path`: its last segment, cut to a
/// label's length.
fn label_of(path: &Path) -> Label {
    let last = path.segments().last().map_or("/", |s| s.as_str());
    Label::parse(last.chars().take(64).collect::<String>()).expect("a label")
}

/// Every name shown is a label, never a path: the tabs, the panel, a line's
/// label and the end's confirmation, with ids that are not the labels.
#[test]
fn names_shown_are_labels() {
    let model = || {
        let shell = Input::Watched(Event::Changed(Process {
            path: p("/p1/x1"),
            label: Label::parse("shell").expect("a label"),
            command: Command::new("sh"),
            status: RUNNING,
            kind: Kind::Plain,
            folder: opened(),
        }));
        showing(24, 100, &["/p1", "/"], vec![project("/p1", "godel"), shell])
    };
    let drawn = buffer(&model(), 24, 100);
    let tab_line = row(&drawn, 0);
    assert!(
        tab_line.contains(" godel ") && !tab_line.contains("p1"),
        "{tab_line}"
    );
    let panel = row(&drawn, 3);
    assert!(panel.contains("shell") && !panel.contains("x1"), "{panel}");
    for (keys, said) in [
        (vec![Input::Key(PREFIX), key('s')], "start in godel: "),
        (vec![Input::Key(PREFIX), key('l')], "rename shell: "),
        (vec![Input::Key(PREFIX), key('e')], "end shell? "),
    ] {
        let foot = row(&buffer(&feed(model(), keys), 24, 100), 23);
        assert!(foot.starts_with(said) && !foot.contains("x1"), "{foot}");
    }
}

/// The tab line draws the view's tabs in the order opened, not by label.
#[test]
fn tabs_are_drawn_in_the_order_opened() {
    let model = showing(
        24,
        100,
        &["/p1", "/", "/p2"],
        vec![project("/p1", "zeta"), project("/p2", "alpha")],
    );
    let tab_line = row(&buffer(&model, 24, 100), 0);
    let at = |label: &str| tab_line.find(label).expect("the tab drawn");
    assert!(
        at(" zeta ") < at(" / ") && at(" / ") < at(" alpha "),
        "{tab_line}"
    );
}

/// The tab row draws `/` and projects only: a session's tab in the view is
/// not drawn, by its label or any other name.
#[test]
fn the_tab_row_draws_only_projects() {
    let model = showing(
        24,
        100,
        &["/", "/p", "/p/s", "/o"],
        vec![
            project("/p", "proj"),
            session("/p/s"),
            changed("/p/s/x", &["sh"], RUNNING),
            session("/o"),
        ],
    );
    let tab_line = row(&buffer(&model, 24, 100), 0);
    assert!(
        tab_line.contains(" / ") && tab_line.contains(" proj "),
        "{tab_line}"
    );
    assert!(
        !tab_line.contains(" s ") && !tab_line.contains(" o "),
        "{tab_line}"
    );
    assert_eq!(model.tabs(), vec![&Path::root(), &p("/p")]);
}

/// `owner`'s status of `value`, heard from the hub.
fn heard(owner: &str, value: serde_json::Value) -> Input {
    Input::Heard(hub::Event::Published {
        topic: wire::Topic::new(p(owner), wire::Name::parse("status").expect("a name")),
        entry: hub::Entry {
            seq: hub::Seq(1),
            time: hub::Time(0),
            version: hub::Version(std::num::NonZeroU64::MIN),
            value,
        },
    })
}

fn state(owner: &str, state: &str) -> Input {
    let value = match state {
        "waiting" => serde_json::json!({"state": "waiting", "waiting_on": "Bash", "worked": true}),
        other => serde_json::json!({ "state": other }),
    };
    heard(owner, value)
}

/// The design's example: `dev` open, `feature-a` waiting on Bash for two
/// minutes, `feature-b` working since now, `feature-c` done unseen five
/// minutes ago, with its report's summary; `research` folded with two
/// working.
#[test]
fn the_panel_with_feedback() {
    let model = showing(
        16,
        60,
        &["/dev", "/research"],
        vec![
            project("/dev", "dev"),
            project("/research", "research"),
            session("/dev/feature-a"),
            session("/dev/feature-b"),
            session("/dev/feature-c"),
            session("/research/exp-runner"),
            session("/research/lit-review"),
        ],
    );
    let model = feed(
        model,
        [
            state("/dev/feature-a", "idle"),
            state("/dev/feature-b", "idle"),
            state("/dev/feature-c", "working"),
            state("/research/exp-runner", "working"),
            state("/research/lit-review", "working"),
            Input::Heard(hub::Event::Live(hub::Seq(1))),
            Input::Tick(0),
            state("/dev/feature-c", "done"),
            Input::Answer(
                Op::LatestReport(p("/dev/feature-c")),
                Reply::Value(serde_json::json!({
                    "seq": 9, "time": 0, "version": 1,
                    "value": {"summary": "added retry to login"},
                })),
            ),
            Input::Tick(180_000),
            state("/dev/feature-a", "waiting"),
            Input::Tick(300_000),
            state("/dev/feature-b", "working"),
            // `research` folded, from its row in the panel.
            Input::Key(PREFIX),
            key('p'),
            code(KeyCode::Down),
            code(KeyCode::Down),
            code(KeyCode::Down),
            code(KeyCode::Down),
            key(' '),
            code(KeyCode::Esc),
        ],
    );
    assert!(model.panel().folded.contains(&p("/research")));
    insta::assert_snapshot!(shown(&model, 16, 60));
}

/// A toast at the foot's left, in the accent colour, the keys beside it:
/// here, a session just started, its row flashing in the panel.
#[test]
fn a_toast() {
    let model = showing(
        12,
        80,
        &["/dev"],
        vec![project("/dev", "dev"), session("/dev/feature-a")],
    );
    let process = Process {
        path: p("/dev/claude-2"),
        label: label_of(&p("/dev/claude-2")),
        command: Command::new("godel").arg("bridge").arg("claude"),
        status: RUNNING,
        kind: Kind::Session,
        folder: Folder::parse("/home/me/shop-api").expect("a folder"),
    };
    let start = Op::Start {
        parent: p("/dev"),
        label: label_of(&p("/dev/claude-2")),
        command: process.command.clone(),
        kind: Kind::Session,
        folder: Some(process.folder.clone()),
        size: None,
    };
    let value = serde_json::to_value(&process).expect("json");
    let model = model.with_user_home(Some("/home/me".into()));
    let model = feed(
        model,
        [
            Input::Answer(start, Reply::Value(value)),
            session("/dev/claude-2"),
        ],
    );
    assert_eq!(
        model.toast(),
        Some("started claude-2 \u{b7} claude \u{b7} ~/shop-api")
    );
    let buffer = buffer(&model, 12, 80);
    assert_eq!(buffer[(0, 11)].fg, Color::Cyan);
    let y = (1..11)
        .find(|y| row(&buffer, *y).contains("claude-2"))
        .expect("its row");
    assert_eq!(buffer[(6, y)].bg, Color::DarkGray, "{:?}", row(&buffer, y));
    insta::assert_snapshot!(shown(&model, 12, 80));
}

/// A frontend of 24 x 80 opened at `/home/u/Repos/godel`, the user's home
/// `/home/u`, `claude` and `codex` found on `PATH`, showing project `dev`
/// in `~/demo/shop-api`, a session in it, and project `web` in
/// `~/Repos/shop-web`.
fn for_a_form() -> Model {
    let at = |path: &str, label: &str, folder: &str| {
        Input::Watched(Event::Project(Project {
            path: p(path),
            label: Label::parse(label).expect("a label"),
            folder: Folder::parse(folder).expect("a folder"),
        }))
    };
    let (model, _) = start(
        "main",
        false,
        TermSize { rows: 24, cols: 80 },
        Folder::parse("/home/u/Repos/godel").expect("a folder"),
    )
    .expect("a view starts");
    let model = model
        .with_user_home(Some("/home/u".into()))
        .with_agents_found(["claude", "codex"].into_iter().collect());
    let inputs = [
        viewed(&["/dev", "/web", "/"]),
        at("/dev", "dev", "/home/u/demo/shop-api"),
        at("/web", "web", "/home/u/Repos/shop-web"),
        Input::Watched(Event::Changed(Process {
            path: p("/dev/s1"),
            label: Label::parse("claude-1").expect("a label"),
            command: Command::new("godel").arg("bridge").arg("claude"),
            status: RUNNING,
            kind: Kind::Session,
            folder: Folder::parse("/home/u/demo/shop-api").expect("a folder"),
        })),
        Input::Watched(Event::Live),
    ];
    feed(model, inputs)
}

/// The session form, at its folder: the agents, those not found dim and
/// said, the list of folders under the field, and the cursor at the end
/// of the text typed.
#[test]
fn the_session_form() {
    let model = feed(
        for_a_form(),
        [Input::Key(PREFIX), key('a'), code(KeyCode::Tab)],
    );
    insta::assert_snapshot!("the_session_form", shown(&model, 24, 80));
    let drawn = buffer(&model, 24, 80);
    let rect = mux_frontend_tui::logic::chrome::form_rect(&model);
    // Found inside the box, not in the panel beside it.
    let cell = |text: &str| {
        (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
            .find(|(x, y)| {
                text.chars().enumerate().all(|(i, c)| {
                    let x = x + u16::try_from(i).expect("short");
                    x < 80 && drawn[(x, *y)].symbol() == c.to_string()
                })
            })
            .map(|at| &drawn[at])
            .expect(text)
    };
    assert!(
        cell("claude").modifier.contains(Modifier::REVERSED),
        "picked"
    );
    // Three not found leave no room to say so: they are dim alone.
    assert!(cell("pi").modifier.contains(Modifier::DIM));
    assert!(cell("agy").modifier.contains(Modifier::DIM));
    assert!(!cell("codex").modifier.contains(Modifier::REVERSED));
    let folder = cell("folder");
    assert_eq!(folder.fg, Color::Cyan, "the field at hand");
    assert!(folder.modifier.contains(Modifier::BOLD));
    assert_ne!(cell("agent").fg, Color::Cyan);
}

/// Every agent is drawn inside the form's box, and one not found says so
/// where the row has room for every such word.
#[test]
fn every_agent_is_drawn_inside_the_form() {
    let sized = |found: &[&'static str], cols: u16| {
        let model = for_a_form().with_agents_found(found.iter().copied().collect());
        let size = TermSize { rows: 24, cols };
        let model = feed(model, [Input::Resized(size), Input::Key(PREFIX), key('a')]);
        let inside = mux_frontend_tui::logic::chrome::form_rect(&model).right() - 1;
        for (agent, x, cols) in mux_frontend_tui::logic::chrome::agent_spans(&model) {
            assert!(x + cols <= inside, "{} past the box", agent.name());
        }
        shown(&model, 24, cols)
    };
    let rows = |found: &[&'static str]| sized(found, 80);
    // At 40 columns the row is cut to the box: the agents it holds are
    // drawn, and none past its edge.
    let narrow = sized(&["claude", "codex"], 40);
    assert!(narrow.contains("claude  pi"), "{narrow}");
    let one_missing = rows(&["claude", "pi", "opencode", "codex"]);
    assert!(
        one_missing.contains("claude  pi  opencode  codex  agy not found"),
        "{one_missing}"
    );
    let three_missing = rows(&["claude", "codex"]);
    assert!(
        three_missing.contains("claude  pi  opencode  codex  agy "),
        "{three_missing}"
    );
    assert!(!three_missing.contains("not found"), "{three_missing}");
}

/// The project form: the folder list first, the view's own folder on top
/// and picked, and the name from it.
#[test]
fn the_project_form() {
    let model = feed(for_a_form(), [Input::Key(PREFIX), key('w')]);
    insta::assert_snapshot!("the_project_form", shown(&model, 24, 80));
}

/// A folder typed that is not there is said in red, and the form's reason
/// takes the row above its foot.
#[test]
fn a_missing_folder_and_a_reason_are_said_in_red() {
    let mut inputs = vec![Input::Key(PREFIX), key('a'), code(KeyCode::Tab)];
    inputs.extend("/nope".chars().map(key));
    inputs.push(Input::Listed {
        dir: "/".into(),
        start: String::new(),
        real: "/".into(),
        entries: Some(vec!["home".into()]),
    });
    let model = feed(for_a_form(), inputs);
    let text = shown(&model, 24, 80);
    assert!(text.contains("/nope"), "{text}");
    assert!(text.contains("not found"), "{text}");
    let drawn = buffer(&model, 24, 80);
    let red = (0..24u16)
        .flat_map(|y| (0..80u16).map(move |x| (x, y)))
        .any(|at| drawn[at].symbol() == "n" && drawn[at].fg == Color::Red);
    assert!(red, "{text}");
    let mut inputs = vec![code(KeyCode::Tab), code(KeyCode::Tab)];
    inputs.extend((0..8).map(|_| code(KeyCode::Backspace)));
    inputs.push(code(KeyCode::Enter));
    let model = feed(feed(for_a_form(), [Input::Key(PREFIX), key('a')]), inputs);
    let drawn = buffer(&model, 24, 80);
    let reason = (0..24u16)
        .map(|y| row(&drawn, y))
        .find(|line| line.contains("is not a name"))
        .expect("the reason drawn");
    assert!(reason.contains('\u{2502}'), "inside the box: {reason}");
}

// The inbox screen.

/// The time the inbox is drawn at, in milliseconds since the epoch.
const NOW: u64 = 1_800_000_000_000;
const MINUTE: u64 = 60_000;

fn intake(id: &str, state: &inbox::Intake) -> Input {
    let id = inbox::ItemId::parse(id).expect("an item id");
    Input::Inbox(hub::Event::Published {
        topic: inbox::intake_topic(&p("/inbox"), &id),
        entry: hub::Entry {
            seq: hub::Seq(1),
            time: hub::Time(0),
            version: hub::Version(std::num::NonZeroU64::MIN),
            value: serde_json::to_value(state).expect("json"),
        },
    })
}

fn unsorted(id: &str, source: inbox::Source, text: &str, links: &[&str], ago: u64) -> Input {
    intake(
        id,
        &inbox::Intake::Unsorted(inbox::Item {
            source,
            text: text.into(),
            links: links.iter().map(|l| l.to_string()).collect(),
            received: NOW - ago,
        }),
    )
}

/// The three items of the design's mockup.
fn three_items() -> Vec<Input> {
    use inbox::Source::{Telegram, Terminal};
    vec![
        unsorted(
            "tg-1-901",
            Telegram,
            "I like this type of transition",
            &["https://instagram.com/reel/Cx1"],
            2 * MINUTE,
        ),
        unsorted(
            "tg-1-902",
            Telegram,
            "remember: ask Riya about the referral",
            &[],
            60 * MINUTE,
        ),
        unsorted(
            "t-0000000000000001",
            Terminal,
            "idea: thread on rust error handling",
            &[],
            180 * MINUTE,
        ),
    ]
}

/// The inbox screen open on a terminal of `rows` x `cols`, over three
/// projects, the intake `/inbox` in `status`, and `items`.
fn inbox_open(rows: u16, cols: u16, status: Status, items: Vec<Input>) -> Model {
    inbox_over(rows, cols, Some(status), items)
}

/// The inbox screen as `inbox_open`, with the intake in `status`, or with
/// none at all.
fn inbox_over(rows: u16, cols: u16, status: Option<Status>, items: Vec<Input>) -> Model {
    let mut tree = vec![
        project("/j", "job-search"),
        project("/c", "content-creation"),
        project("/g", "godel"),
    ];
    tree.extend(status.map(|status| changed("/inbox", &["godel", "inbox", "intake"], status)));
    let model = showing(rows, cols, &["/"], tree);
    let mut inputs = items;
    inputs.push(Input::Inbox(hub::Event::Live(hub::Seq(1))));
    inputs.extend([Input::Key(PREFIX), key('i'), Input::Tick(NOW)]);
    feed(model, inputs)
}

#[test]
fn the_inbox_screen() {
    let model = inbox_open(24, 100, RUNNING, three_items());
    insta::assert_snapshot!(shown(&model, 24, 100));
}

#[test]
fn the_inbox_with_a_stopped_bot() {
    let model = inbox_open(24, 100, Status::Exited(Code::Exit(1)), three_items());
    let drawn = shown(&model, 24, 100);
    assert!(drawn.contains("bot stopped: r to restart"), "{drawn}");
    insta::assert_snapshot!(drawn);
}

#[test]
fn no_bot_says_how_to_set_it_up() {
    use mux_frontend_tui::logic::chrome::{MENU_ITEMS, NO_BOT, foot_note, words};
    let model = inbox_over(24, 100, None, three_items());
    let drawn = shown(&model, 24, 100);
    assert!(
        drawn.contains("no bot: godel inbox setup telegram"),
        "{drawn}"
    );
    assert!(!drawn.contains("r to restart"), "{drawn}");
    insta::assert_snapshot!(drawn);
    let menu = feed(
        showing(24, 100, &["/"], vec![project("/g", "godel")]),
        [Input::Key(PREFIX)],
    );
    // Beside the key guide, and on the `i` of the foot that stands for it.
    assert_eq!(foot_note(&menu), Some(NO_BOT));
    let i = MENU_ITEMS
        .iter()
        .find(|item| item.key == "i")
        .expect("the menu's i");
    assert_eq!(words(&menu, i), "inbox 0, no bot");
}

#[test]
fn a_long_note_is_cut_with_an_ellipsis() {
    let long = "a note far longer than the screen is wide, which goes on and on";
    let items = vec![unsorted(
        "tg-1-905",
        inbox::Source::Telegram,
        long,
        &["https://example.com/a/very/long/link/that/does/not/fit/either"],
        5 * MINUTE,
    )];
    let model = inbox_open(16, 60, RUNNING, items);
    let buf = buffer(&model, 16, 60);
    let rows: Vec<String> = (0..16).map(|y| row(&buf, y)).collect();
    for start in ["example.com/a/", "\"a note far"] {
        let line = rows.iter().find(|r| r.contains(start)).expect("its line");
        assert!(line.ends_with('\u{2026}'), "{rows:#?}");
    }
    insta::assert_snapshot!(shown(&model, 16, 60));
}
