//! The keys sheet: every key of every mode on one sheet, drawn from the
//! same lists the foot, the guide and the palettes use.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use mux_frontend_tui::logic::chrome::{
    ARRANGE_ITEMS, COMMANDS, CONFIRM_ITEMS, HELP_ITEMS, INBOX_ITEMS, Item, LINE_ITEMS,
    MENU_FOOT_ITEMS, MENU_ITEMS, MOUSE_ITEMS, PALETTE_ITEMS, PANEL_ITEMS, PROJECT_FORM_ITEMS,
    RESIZE_ITEMS, SESSION_FORM_ITEMS, WORK_ITEMS, help_lines, help_rect, key_name,
};
use mux_frontend_tui::{Effect, Input, Mode, Model, PREFIX, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;
use wire::Path;
use workspaces::{Command, Event, Folder, Kind, Label, Process, Project, Status};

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

fn wheel(down: bool) -> Input {
    let kind = if down {
        MouseEventKind::ScrollDown
    } else {
        MouseEventKind::ScrollUp
    };
    Input::Mouse(MouseEvent {
        kind,
        column: 50,
        row: 10,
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

/// A frontend showing project `dev` with a session in it.
fn world() -> Model {
    let (model, _) = start("main", false, TERM, folder()).expect("starts");
    let tabs = serde_json::from_value(json!({"tabs": [{"path": "/g"}, {"path": "/"}]}));
    let inputs = vec![
        Input::Viewed(tabs.expect("a view")),
        Input::Watched(Event::Project(Project {
            path: p("/g"),
            label: Label::parse("dev").expect("a label"),
            folder: folder(),
        })),
        Input::Watched(Event::Changed(Process {
            path: p("/g/fa"),
            label: Label::parse("feature-a").expect("a label"),
            command: Command::new("sh"),
            status: Status::Running,
            kind: Kind::Session,
            folder: folder(),
        })),
        Input::Watched(Event::Live),
    ];
    feed(model, inputs).0
}

fn scroll(model: &Model) -> u16 {
    match model.mode() {
        Mode::Help { scroll } => *scroll,
        other => panic!("the keys sheet is not open: {other:?}"),
    }
}

/// Review focus 5: every key of every mode is on the sheet, each with its
/// words, under its section.
#[test]
fn the_help_holds_every_key_of_every_mode() {
    let lines = help_lines(&world());
    let holds = |key: &str, words: &str| lines.iter().any(|(k, w)| k == key && w == words);
    let lists: [(&str, &[Item]); 14] = [
        ("palette", PALETTE_ITEMS),
        ("sheet", HELP_ITEMS),
        ("mouse", MOUSE_ITEMS),
        ("work", WORK_ITEMS),
        ("menu", MENU_ITEMS),
        ("menu foot", MENU_FOOT_ITEMS),
        ("panel", PANEL_ITEMS),
        ("arrange", ARRANGE_ITEMS),
        ("resize", RESIZE_ITEMS),
        ("line", LINE_ITEMS),
        ("session form", SESSION_FORM_ITEMS),
        ("project form", PROJECT_FORM_ITEMS),
        ("inbox", INBOX_ITEMS),
        ("confirm", CONFIRM_ITEMS),
    ];
    for (list, items) in lists {
        for item in items {
            assert!(holds(item.key, item.does), "{list}: {item:?}");
        }
    }
    for command in COMMANDS {
        assert!(holds(&key_name(command.key), command.word), "{command:?}");
    }
    assert!(holds("Alt+arrows", "move focus"));
    let headings: Vec<&str> = (lines.iter())
        .filter(|(k, w)| w.is_empty() && !k.is_empty())
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(
        headings,
        [
            "while working",
            "menu",
            "make",
            "go to",
            "pane",
            "view",
            "panel",
            "arrange",
            "resize",
            "a line",
            "the form",
            "the inbox",
            "a confirmation",
            "a palette",
            "the keys sheet",
            "the mouse"
        ]
    );
}

/// Each section holds every key of its list, however many sections before
/// it name the same key with the same words.
#[test]
fn each_section_holds_every_key_of_its_list() {
    let lines = help_lines(&world());
    let needed: Vec<Item> = WORK_ITEMS.iter().filter(|i| !i.optional).copied().collect();
    let form: Vec<Item> = [SESSION_FORM_ITEMS, PROJECT_FORM_ITEMS].concat();
    let sections: [(&str, &[Item]); 12] = [
        ("while working", &needed),
        ("menu", MENU_FOOT_ITEMS),
        ("panel", PANEL_ITEMS),
        ("arrange", ARRANGE_ITEMS),
        ("resize", RESIZE_ITEMS),
        ("a line", LINE_ITEMS),
        ("the form", &form),
        ("the inbox", INBOX_ITEMS),
        ("a confirmation", CONFIRM_ITEMS),
        ("a palette", PALETTE_ITEMS),
        ("the keys sheet", HELP_ITEMS),
        ("the mouse", MOUSE_ITEMS),
    ];
    for (heading, items) in sections {
        let start = (lines.iter())
            .position(|(k, w)| k == heading && w.is_empty())
            .unwrap_or_else(|| panic!("no heading {heading}"));
        let end = (lines.iter().enumerate().skip(start + 1))
            .find(|(_, (k, w))| w.is_empty() && !k.is_empty())
            .map_or(lines.len(), |(at, _)| at);
        let under = &lines[start + 1..end];
        for item in items {
            assert!(
                under.iter().any(|(k, w)| k == item.key && w == item.does),
                "{heading}: {item:?} not in {under:?}"
            );
        }
    }
}

#[test]
fn question_mark_opens_the_keys_sheet() {
    let (model, _) = feed(world(), [prefix(), key('?')]);
    assert_eq!(model.mode(), &Mode::Help { scroll: 0 });
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(&model, frame)).expect("a draw");
    let shown = format!("{}", terminal.backend());
    assert!(shown.contains(" keys "), "{shown}");
    assert!(
        shown.contains("\u{2191}\u{2193} scroll \u{b7} Esc"),
        "{shown}"
    );
    assert!(shown.contains("while working"), "{shown}");
    let rect = help_rect(&model);
    assert_eq!((rect.x, rect.width), (1, TERM.cols - 2));
}

#[test]
fn arrows_and_wheel_scroll_and_stop_at_the_ends() {
    let (model, _) = feed(world(), [prefix(), key('?'), code(KeyCode::Up)]);
    assert_eq!(scroll(&model), 0);
    let (model, _) = feed(model, [code(KeyCode::Down), code(KeyCode::Down)]);
    assert_eq!(scroll(&model), 2);
    let (model, _) = feed(model, [wheel(true)]);
    assert_eq!(scroll(&model), 5);
    let (model, _) = feed(model, [wheel(false), code(KeyCode::Up)]);
    assert_eq!(scroll(&model), 1);
    let inside = help_rect(&model).height - 2;
    let last = u16::try_from(help_lines(&world()).len()).expect("short") - inside;
    let (model, _) = feed(model, (0..200).map(|_| code(KeyCode::Down)));
    assert_eq!(scroll(&model), last);
    let (model, _) = feed(model, [wheel(true)]);
    assert_eq!(scroll(&model), last);
}

/// Scrolled to its end on a short terminal, the sheet made taller keeps
/// its last row at its bottom, and Down then stays.
#[test]
fn a_taller_terminal_keeps_the_sheet_scrolled_to_its_end() {
    let short = TermSize { rows: 10, cols: 80 };
    let (model, _) = feed(world(), [Input::Resized(short), prefix(), key('?')]);
    let (model, _) = feed(model, (0..200).map(|_| code(KeyCode::Down)));
    let last = |model: &Model| {
        let inside = help_rect(model).height - 2;
        u16::try_from(help_lines(&world()).len()).expect("short") - inside
    };
    assert_eq!(scroll(&model), last(&model));
    let (model, _) = feed(model, [Input::Resized(TERM)]);
    assert_eq!(scroll(&model), last(&model));
    let (model, _) = feed(model, [code(KeyCode::Down)]);
    assert_eq!(scroll(&model), last(&model));
    let (model, _) = feed(model, [code(KeyCode::Up)]);
    assert_eq!(scroll(&model), last(&model) - 1, "the first Up moves it");
}

#[test]
fn esc_q_or_question_mark_close_it() {
    for close in [code(KeyCode::Esc), key('q'), key('?')] {
        let (model, effects) = feed(world(), [prefix(), key('?'), close]);
        assert_eq!(model.mode(), &Mode::Work);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Exit(_))));
    }
    // Ctrl+Space while open is ignored, and another key leaves it open.
    let (model, _) = feed(world(), [prefix(), key('?'), prefix(), key('x')]);
    assert_eq!(scroll(&model), 0);
}

#[test]
fn the_keys_sheet_as_drawn() {
    let (model, _) = feed(world(), [prefix(), key('?')]);
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(&model, frame)).expect("a draw");
    insta::assert_snapshot!(format!("{}", terminal.backend()));
}
