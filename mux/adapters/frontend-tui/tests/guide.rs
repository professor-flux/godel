//! The foot while working names every key it shows, and after the prefix
//! the key guide shows every menu key in four groups above the foot.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux_frontend_tui::logic::chrome::{
    COMMANDS, MENU_ITEMS, Press, Spot, WORK_ITEMS, foot, guide_items, guide_rect, key_name, spot,
};
use mux_frontend_tui::{Effect, Input, Mode, Model, PREFIX, TermSize, draw, start, step};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use serde_json::json;
use wire::Path;
use workspaces::{Command, Event, Folder, Kind, Label, Process, Project, Status};

const TERM: TermSize = TermSize {
    rows: 40,
    cols: 140,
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

/// A frontend on a terminal of `size`, showing project `dev` with session
/// `feature-a` in focus.
fn world(size: TermSize) -> Model {
    let (model, _) = start("main", false, size, folder()).expect("starts");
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

fn drawn(model: &Model, size: TermSize) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(size.cols, size.rows)).expect("a terminal");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    terminal.backend().buffer().clone()
}

fn line(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn the_work_foot_is_the_short_set() {
    let shown: Vec<_> = WORK_ITEMS
        .iter()
        .map(|i| (i.key, i.does, i.press))
        .collect();
    assert_eq!(
        shown,
        [
            ("Ctrl+Space", "menu", Press::Menu),
            ("a", "session", Press::Action('a')),
            ("Space", "find", Press::Action(' ')),
            (":", "commands", Press::Action(':')),
            ("?", "keys", Press::Action('?')),
        ]
    );
    assert!(!WORK_ITEMS[0].optional);
    assert!(WORK_ITEMS[1..].iter().all(|i| i.optional));
}

#[test]
fn the_work_foot_has_no_bare_key() {
    for cols in 1..=200 {
        let size = TermSize { rows: 24, cols };
        let model = world(size);
        let placed = foot(&model, cols);
        for place in &placed {
            assert!(
                place.worded || !place.item.optional,
                "{cols}: {:?} bare",
                place.item
            );
        }
        let menu = placed.first().expect("the menu always stays");
        assert_eq!(menu.item.press, Press::Menu);
        // `Ctrl+Space menu` whole wherever it fits.
        if cols >= 18 {
            assert!(menu.worded, "{cols}");
        }
        // Items leave whole, from the right.
        let kept: Vec<_> = placed.iter().map(|p| p.index).collect();
        assert_eq!(kept, (0..kept.len()).collect::<Vec<_>>(), "{cols}");
        let end = placed.last().map_or(0, |p| p.x + p.width);
        assert!(end <= cols.max(menu.width), "{cols}: {end}");
    }
}

#[test]
fn the_menu_shows_the_guide_in_four_groups() {
    let (model, _) = feed(world(TERM), [prefix()]);
    let buffer = drawn(&model, TERM);
    let rect = guide_rect(&model);
    assert!(!rect.is_empty());
    assert_eq!((rect.x, rect.width), (1, TERM.cols - 2));
    assert_eq!(rect.bottom(), TERM.rows - 1, "just above the foot");
    assert_eq!(
        rect.height,
        6 + 3,
        "the longest group, go to, a title and a border"
    );
    let titles = line(&buffer, rect.y + 1);
    let at: Vec<usize> = ["make", "go to", "pane", "view"]
        .iter()
        .map(|t| {
            titles
                .find(t)
                .unwrap_or_else(|| panic!("{t} in {titles:?}"))
        })
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{titles:?}");
    let mut terminal = Terminal::new(TestBackend::new(TERM.cols, TERM.rows)).expect("a terminal");
    terminal.draw(|frame| draw(&model, frame)).expect("a draw");
    insta::assert_snapshot!(format!("{}", terminal.backend()));
}

#[test]
fn the_menu_foot_says_esc_cancel() {
    let (model, _) = feed(world(TERM), [prefix()]);
    let placed = foot(&model, TERM.cols);
    let shown: Vec<_> = placed.iter().map(|p| (p.item.key, p.item.does)).collect();
    assert_eq!(shown, [("Esc", "cancel")]);
    let buffer = drawn(&model, TERM);
    assert!(line(&buffer, TERM.rows - 1).contains(" Esc  cancel "));
}

/// Where the guide does not fit, it is not drawn, and the foot shows the
/// menu's keys.
#[test]
fn a_guide_that_does_not_fit_leaves_the_keys_at_the_foot() {
    let small = TermSize { rows: 9, cols: 60 };
    let (model, _) = feed(world(small), [prefix()]);
    assert!(guide_rect(&model).is_empty());
    let placed = foot(&model, small.cols);
    assert_eq!(placed.first().map(|p| p.item), MENU_ITEMS.first().copied());
}

/// The foot that names the menu's keys says `f` shows the panel while the
/// panel is hidden, as the guide does.
#[test]
fn the_foots_menu_says_show_panel_while_the_panel_is_hidden() {
    let small = TermSize { rows: 9, cols: 300 };
    let words = |model: &mux_frontend_tui::Model| -> &'static str {
        let placed = foot(model, small.cols);
        let f = placed.iter().find(|p| p.item.press == Press::Action('f'));
        let f = f.expect("f at the foot");
        assert!(f.worded, "room for its words");
        f.item.does
    };
    let (model, _) = feed(world(small), [prefix()]);
    assert!(guide_rect(&model).is_empty());
    assert_eq!(words(&model), "hide panel");
    let (model, _) = feed(model, [key('f'), prefix()]);
    assert!(!model.panel().shown);
    assert_eq!(words(&model), "show panel");
    let buffer = drawn(&model, small);
    assert!(line(&buffer, small.rows - 1).contains(" show panel "));
}

#[test]
fn menu_items_agree_with_commands() {
    assert_eq!(MENU_ITEMS.len(), COMMANDS.len());
    for (item, command) in MENU_ITEMS.iter().zip(COMMANDS) {
        assert_eq!(item.key, key_name(command.key));
        assert_eq!(item.does, command.word);
        assert_eq!(item.press, Press::Action(command.key));
        assert!(!item.optional);
    }
}

#[test]
fn arrows_walk_the_guide_in_its_order() {
    let (mut model, _) = feed(world(TERM), [prefix()]);
    for (at, command) in COMMANDS.iter().enumerate() {
        assert_eq!(model.menu(), at);
        let (cell, _) = guide_items(&model)
            .into_iter()
            .find(|(_, c)| *c == command.key)
            .expect("on the guide");
        let buffer = drawn(&model, TERM);
        let lit = &buffer[(cell.x + 1, cell.y)];
        assert!(lit.modifier.contains(Modifier::REVERSED), "{command:?}");
        model = feed(model, [code(KeyCode::Down)]).0;
    }
    assert_eq!(model.menu(), 0, "round the end");
    let (model, _) = feed(model, [code(KeyCode::Up)]);
    assert_eq!(model.menu(), COMMANDS.len() - 1);
}

#[test]
fn a_letter_or_enter_or_a_click_runs_its_item() {
    let zoomed = |model: &Model| model.zoom_of(&p("/g")) == Some(&p("/g/fa"));
    let (model, _) = feed(world(TERM), [prefix(), key('z')]);
    assert!(zoomed(&model));
    let at = COMMANDS.iter().position(|c| c.key == 'z').expect("zoom");
    let mut inputs = vec![prefix()];
    inputs.extend((0..at).map(|_| code(KeyCode::Down)));
    inputs.push(code(KeyCode::Enter));
    let (model, _) = feed(world(TERM), inputs);
    assert!(zoomed(&model));
    let (model, _) = feed(world(TERM), [prefix()]);
    let (cell, _) = guide_items(&model)
        .into_iter()
        .find(|(_, c)| *c == 'z')
        .expect("on the guide");
    assert_eq!(spot(&model, cell.x + 1, cell.y), Spot::Guide('z'));
    let (model, _) = feed(model, [click(cell.x + 1, cell.y)]);
    assert!(zoomed(&model));
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn another_key_cancels() {
    for other in [key('x'), code(KeyCode::Esc), code(KeyCode::Tab)] {
        let (model, effects) = feed(world(TERM), [prefix(), other]);
        assert_eq!(model.mode(), &Mode::Work);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Call(_))));
    }
}

/// While the panel is hidden, `f` says it shows it: in the guide, in the
/// commands palette and on the keys sheet.
#[test]
fn f_says_show_panel_while_the_panel_is_hidden() {
    use mux_frontend_tui::logic::chrome::help_lines;
    use mux_frontend_tui::logic::palette::{Entry, entries};
    let model = world(TERM);
    let (hidden, _) = feed(model, [prefix(), key('f')]);
    assert!(!hidden.panel().shown);
    let (guided, _) = feed(hidden, [prefix()]);
    let buffer = drawn(&guided, TERM);
    let rect = guide_rect(&guided);
    let text: String = (rect.y..rect.bottom()).map(|y| line(&buffer, y)).collect();
    assert!(
        text.contains("show panel") && !text.contains("hide panel"),
        "{text}"
    );
    let (sheet, _) = feed(guided, [key('?')]);
    let lines = help_lines(&sheet);
    assert!(
        lines.contains(&("f".into(), "show panel".into())),
        "{lines:?}"
    );
    let (open, _) = feed(sheet, [code(KeyCode::Esc), prefix(), key(':')]);
    let (open, _) = feed(open, "show".chars().map(key));
    let palette = open.palette().expect("open");
    assert_eq!(entries(&open, palette).first(), Some(&Entry::Command('f')));
    let buffer = drawn(&open, TERM);
    let text: String = (0..TERM.rows).map(|y| line(&buffer, y)).collect();
    assert!(text.contains("show the panel"), "{text}");
    // Shown again, it says it hides it.
    let (shown, _) = feed(open, [code(KeyCode::Esc), prefix(), key('f'), prefix()]);
    let buffer = drawn(&shown, TERM);
    let rect = guide_rect(&shown);
    let text: String = (rect.y..rect.bottom()).map(|y| line(&buffer, y)).collect();
    assert!(text.contains("hide panel"), "{text}");
}

/// A key pressed after the prefix, or clicked in the guide, that would do
/// nothing says why at the foot, as the commands palette does: `r` on a
/// process that runs says `it is running`.
#[test]
fn a_key_that_would_do_nothing_says_why() {
    use mux_frontend_tui::logic::chrome::why_not;
    let at_root = || feed(world(TERM), [prefix(), key('t')]).0;
    assert_eq!(at_root().shown(), Some(&p("/")));
    let made: [&dyn Fn() -> Model; 2] = [&|| world(TERM), &at_root];
    let mut refused = Vec::new();
    for made in made {
        for command in COMMANDS {
            let Some(why) = why_not(&made(), command) else {
                continue;
            };
            refused.push((command.key, why));
            let (pressed, effects) = feed(made(), [prefix(), key(command.key)]);
            let (guided, _) = feed(made(), [prefix()]);
            let (cell, _) = (guide_items(&guided).into_iter())
                .find(|(_, key)| *key == command.key)
                .expect("in the guide");
            let (clicked, clicks) = feed(guided, [click(cell.x, cell.y)]);
            for (model, effects) in [(pressed, effects), (clicked, clicks)] {
                let c = command.key;
                assert_eq!(model.error(), Some(why), "{c}");
                assert_eq!(model.mode(), &Mode::Work, "{c}");
                assert!(!effects.iter().any(|e| matches!(e, Effect::Call(_))), "{c}");
                let buffer = drawn(&model, TERM);
                assert!(line(&buffer, TERM.rows - 1).contains(why), "{c}");
            }
        }
    }
    assert!(refused.contains(&('r', "it is running")), "{refused:?}");
    assert!(refused.contains(&('n', "no other pane")), "{refused:?}");
}
