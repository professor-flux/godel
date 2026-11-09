//! The frontend's `step`: inputs in, effects out.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux::{
    Arrangement, Change, Direction, Float, Split, View, Weight, adopt, apply, beside, float, hide,
    move_pane, nudge, settle, tile,
};
use mux_frontend_tui::{
    Effect, Field, Held, Input, Mode, Model, Op, PREFIX, PaneState, Reply, TermSize, start, step,
};
use proptest::prelude::*;
use wire::Path;
use workspaces::{
    Code, Command, Event, Folder, Kind, Label, MAX_COLS, MAX_ROWS, Output, Process, Project, Size,
    Status,
};

const TERM: TermSize = TermSize { rows: 24, cols: 80 };

fn sized(rows: u16, cols: u16) -> Size {
    Size::new(rows, cols).expect("a size in bounds")
}

fn opened() -> Folder {
    Folder::parse("/work").expect("a folder")
}

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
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

fn sh() -> Command {
    Command::new("sh").arg("-i")
}

fn changed(path: &str, status: Status) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: label_of(&p(path)),
        command: sh(),
        status,
        kind: Kind::Plain,
        folder: Folder::parse("/work").expect("a folder"),
    }))
}

fn session(path: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: label_of(&p(path)),
        command: Command::new("claude"),
        status: RUNNING,
        kind: Kind::Session,
        folder: opened(),
    }))
}

/// The project at `path`, labelled `label`, in folder `/repo`.
fn project(path: &str, label: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: Folder::parse("/repo").expect("a folder"),
    }))
}

/// A frontend showing the tab of project `/g`, labelled `godel`, with
/// `procs` in the tree.
fn in_project(procs: &[(&str, Status)]) -> Model {
    let mut inputs = vec![viewed(&["/g", "/"]), project("/g", "godel")];
    inputs.extend(tree(procs));
    feed(begun(), inputs).0
}

/// The start of what `path`'s parent and last segment say, of `kind`.
fn start_of(path: &str, kind: Kind) -> Op {
    let path = p(path);
    Op::Start {
        parent: path.parent(),
        label: label_of(&path),
        command: Command::new("claude"),
        kind,
        folder: None,
        size: None,
    }
}

/// What workspaces answers a start that drew `path`.
fn drew(path: &str, kind: Kind) -> Reply {
    let path = p(path);
    Reply::Value(serde_json::json!({
        "path": path.to_string(),
        "label": label_of(&path),
        "command": {"argv": ["claude"], "env": []},
        "status": "Running",
        "kind": kind,
        "folder": "/repo",
    }))
}

fn start_answered(path: &str, kind: Kind, reply: Reply) -> Input {
    Input::Answer(start_of(path, kind), reply)
}

fn closes(effects: &[Effect]) -> usize {
    calls(effects)
        .iter()
        .filter(|op| matches!(op, Op::Close(_)))
        .count()
}

/// A frontend of view `main` at `TERM`.
fn begun() -> Model {
    start("main", false, TERM, opened())
        .expect("a view starts")
        .0
}

/// Feeds `inputs` in order, gathering every effect.
fn feed(mut model: Model, inputs: impl IntoIterator<Item = Input>) -> (Model, Vec<Effect>) {
    let mut all = Vec::new();
    for input in inputs {
        let (next, effects) = step(model, input);
        model = next;
        all.extend(effects);
    }
    (model, all)
}

/// The tree watch's first sending: each process, then `Live`.
fn tree(procs: &[(&str, Status)]) -> Vec<Input> {
    let mut inputs: Vec<Input> = procs.iter().map(|(a, s)| changed(a, *s)).collect();
    inputs.push(Input::Watched(Event::Live));
    inputs
}

fn viewed(tabs: &[&str]) -> Input {
    let json = serde_json::json!({ "tabs": tabs.iter().map(|t| serde_json::json!({"path": t})).collect::<Vec<_>>() });
    Input::Viewed(serde_json::from_value::<View>(json).expect("a view"))
}

/// A frontend showing `/` with these processes in the tree.
fn showing(procs: &[(&str, Status)]) -> (Model, Vec<Effect>) {
    let mut inputs = vec![viewed(&["/"])];
    inputs.extend(tree(procs));
    feed(begun(), inputs)
}

fn sends(effects: &[Effect]) -> Vec<(Path, Vec<u8>)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Call(Op::Send { path, bytes }) => Some((path.clone(), bytes.clone())),
            _ => None,
        })
        .collect()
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

fn drawn(model: &Model) -> Vec<Path> {
    model
        .layout()
        .map(|l| l.drawn.into_iter().map(|(path, _)| path).collect())
        .unwrap_or_default()
}

fn area_of(model: &Model, path: &Path) -> Size {
    let layout = model.layout().expect("a tab shown");
    let (_, area) = layout
        .drawn
        .iter()
        .find(|(q, _)| q == path)
        .expect("the process drawn");
    sized(area.rows.get(), area.cols.get())
}

fn screen(path: &str, size: Size, bytes: &[u8]) -> Input {
    Input::Output(p(path), Output::Screen(size, bytes.to_vec()))
}

const RUNNING: Status = Status::Running;

#[test]
fn a_view_named_as_a_part_is_refused() {
    for part in [
        "hub",
        "workspaces",
        "mux",
        "bridge",
        "daemon",
        "board",
        "install",
        "guide",
        "view",
    ] {
        assert!(start(part, false, TERM, opened()).is_err(), "{part}");
    }
    assert!(start("a/b", false, TERM, opened()).is_err());
    assert!(start("", false, TERM, opened()).is_err());
    let (_, effects) = start("main", false, TERM, opened()).unwrap();
    assert_eq!(
        effects,
        vec![Effect::Call(Op::WatchView), Effect::Call(Op::WatchTree)]
    );
}

#[test]
fn inside_godel_is_refused() {
    let why = start("main", true, TERM, opened()).err().unwrap();
    assert!(why.contains("GODEL_PATH"), "{why}");
}

#[test]
fn an_empty_view_opens_a_tab_of_the_root_and_shows_the_first() {
    let (model, effects) = feed(begun(), [viewed(&[])]);
    assert_eq!(calls(&effects), vec![Op::Open(Path::root())]);
    let (model, _) = feed(model, [viewed(&["/x", "/"])]);
    assert_eq!(model.shown(), Some(&p("/x")));
}

#[test]
fn keys_reach_only_the_focus() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING)]);
    assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
    assert_eq!(model.focus(), Some(&p("/a")));

    let (model, effects) = feed(model, [key('x')]);
    assert_eq!(sends(&effects), vec![(p("/a"), b"x".to_vec())]);

    let (model, effects) = feed(model, [prefix(), key('n')]);
    assert_eq!(sends(&effects), vec![]);
    assert_eq!(model.focus(), Some(&p("/b")));

    let (model, effects) = feed(model, [prefix(), prefix()]);
    assert_eq!(sends(&effects), vec![(p("/b"), vec![0x00])]);

    let (model, effects) = feed(model, [Input::Paste("hi".into())]);
    assert_eq!(sends(&effects), vec![(p("/b"), b"hi".to_vec())]);

    let arranging = [prefix(), key('m'), key('h'), key('d'), key('x')];
    let (model, effects) = feed(model, arranging);
    assert_eq!(sends(&effects), vec![]);
    let (_, effects) = feed(model, [code(KeyCode::Esc), key('m')]);
    assert_eq!(sends(&effects), vec![(p("/a"), b"m".to_vec())]);
}

#[test]
fn a_key_after_the_prefix_that_binds_nothing_cancels() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(model, [prefix(), key('z')]);
    assert_eq!(sends(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    let (_, effects) = feed(model, [key('z')]);
    assert_eq!(sends(&effects), vec![(p("/a"), b"z".to_vec())]);
}

#[test]
fn focus_moves_when_its_process_leaves() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/b")));
    let (model, effects) = feed(model, [Input::Watched(Event::Ended(p("/b")))]);
    assert_eq!(model.focus(), Some(&p("/c")));
    assert!(effects.contains(&Effect::Detach(p("/b"))));
    // The last one leaving: none is in focus.
    let (model, _) = feed(
        model,
        [
            Input::Watched(Event::Ended(p("/a"))),
            Input::Watched(Event::Ended(p("/c"))),
        ],
    );
    assert_eq!(model.focus(), None);
}

#[test]
fn panes_and_focus_go_in_label_order() {
    // Paths sort capitals first; labels compare lowercased, so `/a` comes
    // before `/B` before `/c` in the layout, for `NextPane`, and when focus
    // leaves.
    let wide = TermSize {
        rows: 24,
        cols: 120,
    };
    let procs = [("/c", RUNNING), ("/B", RUNNING), ("/a", RUNNING)];
    let (model, _) = showing_on(wide, &procs);
    assert_eq!(drawn(&model), vec![p("/a"), p("/B"), p("/c")]);
    assert_eq!(model.focus(), Some(&p("/a")));
    let (model, _) = feed(model, [prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/B")));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/B")))]);
    assert_eq!(model.focus(), Some(&p("/c")));
}

#[test]
fn focus_follows_the_layout() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)]);
    let inputs = [prefix(), key('f'), prefix(), key('n'), prefix(), key('n')];
    let (model, _) = feed(model, inputs);
    assert_eq!(model.focus(), Some(&p("/c")));
    let (model, effects) = feed(model, [Input::Resized(TermSize { rows: 24, cols: 40 })]);
    assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert!(effects.contains(&Effect::Detach(p("/c"))));
}

#[test]
fn a_tab_is_laid_out_by_its_arrangement() {
    let root = Path::root();
    let view = apply(&View::empty(), &root, &Change::Open(root.clone())).expect("opens");
    let hiding = Arrangement {
        hidden: vec![p("/b")],
        ..Arrangement::default()
    };
    let arrange = Change::Arrange(root.clone(), Some(hiding));
    let view = apply(&view, &root, &arrange).expect("arranges");
    let inputs = std::iter::once(Input::Viewed(view));
    let (model, _) = feed(
        begun(),
        inputs.chain(tree(&[("/a", RUNNING), ("/b", RUNNING)])),
    );
    assert_eq!(drawn(&model), vec![p("/a")]);
}

/// Review Focus 5: a focus kept for a tab not shown, whose process ended
/// meanwhile, never receives keys when the tab is shown again.
#[test]
fn a_stale_focus_of_a_tab_not_shown_moves_when_it_is_shown() {
    let (model, _) = feed(
        begun(),
        [viewed(&["/x", "/y"])].into_iter().chain(tree(&[
            ("/x", RUNNING),
            ("/x/a", RUNNING),
            ("/x/b", RUNNING),
            ("/y", RUNNING),
        ])),
    );
    let (model, _) = feed(model, [prefix(), key('f'), prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/x/a")));
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/y")));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/x/a")))]);
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/x")));
    assert_eq!(model.focus(), Some(&p("/x/b")));
    let (_, effects) = feed(model, [key('k')]);
    assert_eq!(sends(&effects), vec![(p("/x/b"), b"k".to_vec())]);
}

fn other_input() -> impl Strategy<Value = Input> {
    let path = prop::sample::select(vec!["/a", "/b", "/c", "/a/k", "/x"]).prop_map(p);
    let other = prop::sample::select(vec!["/a", "/c", "/a/k", "/x"]).prop_map(p);
    let status = prop_oneof![
        Just(Status::Running),
        Just(Status::Saved),
        (0u32..3).prop_map(|n| Status::Exited(Code::Exit(n))),
    ];
    let size = (1u16..60, 1u16..100).prop_map(|(rows, cols)| sized(rows, cols));
    let output = prop_oneof![
        prop::collection::vec(any::<u8>(), 0..32).prop_map(Output::Bytes),
        size.clone().prop_map(Output::Resized),
        size.clone()
            .prop_map(|s| Output::Screen(s, b"\x1b[?1h".to_vec())),
        (0u32..3).prop_map(|n| Output::Exited(Code::Signal(n))),
    ];
    let op = prop_oneof![
        Just(Op::WatchView),
        Just(Op::WatchTree),
        path.clone().prop_map(Op::Attach),
        path.clone().prop_map(Op::Close),
        path.clone().prop_map(|path| Op::Send {
            path,
            bytes: b"q".to_vec()
        }),
    ];
    let reply = prop_oneof![
        Just(Reply::Value(serde_json::Value::Null)),
        Just(Reply::Value(
            serde_json::json!({ "tabs": [{"path": "/"}, {"path": "/x"}] })
        )),
        Just(Reply::Refused("Exists".into())),
        Just(Reply::Refused("NotReading".into())),
        Just(Reply::Failed("down".into())),
    ];
    let held = prop_oneof![
        path.clone().prop_map(Held::Attach),
        Just(Held::Tree),
        Just(Held::View),
    ];
    let button = prop::sample::select(vec![
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
    ]);
    // Anywhere, for what is not a press; a press only where it is no user's
    // move of focus: the foot's first item, the panel's edge and its rows
    // below the tree.
    let anywhere = (0..TERM.cols, 0..TERM.rows);
    let no_move = prop_oneof![
        Just((1, TERM.rows - 1)),
        (1..TERM.rows - 1).prop_map(|row| (23, row)),
        (0u16..23, 12..TERM.rows - 1),
    ];
    let mouse = prop_oneof![
        (prop::bool::ANY, anywhere.clone()).prop_map(|(up, at)| {
            let kind = if up {
                MouseEventKind::ScrollUp
            } else {
                MouseEventKind::ScrollDown
            };
            (kind, at)
        }),
        (button.clone(), anywhere.clone()).prop_map(|(b, at)| (MouseEventKind::Drag(b), at)),
        (button.clone(), anywhere).prop_map(|(b, at)| (MouseEventKind::Up(b), at)),
        (button, no_move).prop_map(|(b, at)| (MouseEventKind::Down(b), at)),
    ]
    .prop_map(|(kind, (column, row))| {
        Input::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    });
    prop_oneof![
        prop::sample::select(vec![vec!["/"], vec!["/", "/x"], vec!["/x", "/"]])
            .prop_map(|tabs| viewed(&tabs)),
        (other.clone(), status).prop_map(|(path, status)| Input::Watched(Event::Changed(
            Process {
                label: label_of(&path),
                path,
                command: sh(),
                status,
                kind: Kind::Plain,
                folder: opened(),
            }
        ))),
        other.prop_map(|path| Input::Watched(Event::Ended(path))),
        (path.clone(), output).prop_map(|(path, o)| Input::Output(path, o)),
        (0u64..100_000).prop_map(Input::Tick),
        (op, reply).prop_map(|(op, reply)| Input::Answer(op, reply)),
        held.prop_map(Input::Lost),
        Just(prefix()),
        Just(code(KeyCode::Esc)),
        prop::sample::select(vec!['m', 'h', 'd']).prop_map(key),
        mouse,
    ]
}

proptest! {
    #[test]
    fn only_the_user_moves_focus(inputs in prop::collection::vec(other_input(), 1..40)) {
        let (mut model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)]);
        (model, _) = feed(model, [prefix(), key('n')]);
        prop_assert_eq!(model.focus(), Some(&p("/b")));
        for input in inputs {
            let before = model.focus().cloned();
            (model, _) = step(model, input);
            if let Some(before) = before
                && drawn(&model).contains(&before)
            {
                prop_assert_eq!(model.focus(), Some(&before));
            }
        }
    }
}

#[test]
fn end_waits_for_confirmation() {
    let (model, _) = showing(&[("/a", RUNNING), ("/a/k", RUNNING), ("/b", RUNNING)]);
    let (model, effects) = feed(model, [prefix(), key('e')]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Confirm(vec![p("/a"), p("/a/k")]));

    let (model, effects) = feed(model, [key('n')]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);

    let (_, effects) = feed(model, [prefix(), key('e'), key('y')]);
    assert_eq!(calls(&effects), vec![Op::End(p("/a"))]);
}

fn any_key() -> impl Strategy<Value = Input> {
    prop_oneof![
        Just(prefix()),
        prop::sample::select(vec![
            'a', 'p', 'f', 'c', 't', 'n', 's', 'r', 'e', 'q', 'y', 'x', ' ', 'm', 'h', 'd'
        ])
        .prop_map(key),
        prop::sample::select(vec![
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Backspace
        ])
        .prop_map(code),
    ]
}

proptest! {
    #[test]
    fn only_end_ends_a_process(keys in prop::collection::vec(any_key(), 1..60)) {
        let (mut model, _) =
            showing(&[("/a", RUNNING), ("/a/k", RUNNING), ("/b", Status::Exited(Code::Exit(0)))]);
        for input in keys {
            let was = model.mode().clone();
            let is_y = input == key('y');
            let is_e = input == key('e');
            let is_enter = input == Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            let effects;
            (model, effects) = step(model, input);
            let ends = calls(&effects).into_iter().filter(|op| matches!(op, Op::End(_))).count();
            if ends > 0 {
                prop_assert!(is_y && matches!(was, Mode::Confirm(_)), "an End from {:?}", was);
            }
            if matches!(model.mode(), Mode::Confirm(_)) {
                prop_assert!(
                    is_e && matches!(was, Mode::Prefix | Mode::InPanel | Mode::Confirm(_))
                        || is_enter && was == Mode::Prefix,
                    "a confirm from {:?}",
                    was
                );
            }
        }
    }
}

#[test]
fn the_frontend_in_use_sets_the_sizes() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('f')]);
    let a = area_of(&model, &p("/a"));
    let b = area_of(&model, &p("/b"));
    let (model, _) = feed(
        model,
        [
            screen("/a", sized(10, 10), b""),
            screen("/b", b, b""),
            screen("/c", sized(3, 7), b""),
        ],
    );
    let (_, effects) = feed(model, [key('x')]);
    let mut resizes: Vec<Op> = calls(&effects)
        .into_iter()
        .filter(|op| matches!(op, Op::Resize { .. }))
        .collect();
    resizes.sort_by_key(|op| format!("{op:?}"));
    assert_eq!(resizes.len(), 2, "{resizes:?}");
    assert!(resizes.contains(&Op::Resize {
        path: p("/a"),
        size: a
    }));
    assert!(
        resizes
            .iter()
            .any(|op| matches!(op, Op::Resize { path, .. } if *path == p("/c")))
    );
}

#[test]
fn start_gets_its_area() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(model, [prefix(), key('s')]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Process(Path::root()), String::new())
    );
    let mut inputs = Vec::new();
    inputs.extend("shell bash -l".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    let started: Vec<Op> = calls(&effects)
        .into_iter()
        .filter(|op| matches!(op, Op::Start { .. }))
        .collect();
    assert_eq!(started.len(), 1);
    let Op::Start {
        parent,
        label,
        command,
        size,
        ..
    } = &started[0]
    else {
        unreachable!()
    };
    assert_eq!(parent, &Path::root());
    assert_eq!(label.as_str(), "shell");
    assert_eq!(command, &Command::new("bash").arg("-l"));
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(
        model.pending(),
        None,
        "nothing is pending before the answer"
    );
    let answer = Input::Answer(started[0].clone(), drew("/shell", Kind::Plain));
    let (model, _) = feed(model, [answer]);
    assert_eq!(model.pending(), Some(&p("/shell")));

    let (model, _) = feed(model, [changed("/shell", RUNNING)]);
    assert_eq!(model.focus(), Some(&p("/shell")));
    assert_eq!(*size, Some(area_of(&model, &p("/shell"))));
    assert_eq!(model.pending(), None);
}

#[test]
fn a_line_with_no_command_starts_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('s')];
    inputs.extend("shell".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert!(
        !calls(&effects)
            .iter()
            .any(|op| matches!(op, Op::Start { .. }))
    );
    assert!(model.error().is_some());
}

#[test]
fn exit_keeps_the_pane() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(
        model,
        [
            screen("/a", sized(22, 80), b""),
            Input::Output(p("/a"), Output::Bytes(b"hello".to_vec())),
            Input::Output(p("/a"), Output::Exited(Code::Exit(1))),
            changed("/a", Status::Exited(Code::Exit(1))),
            Input::Lost(Held::Attach(p("/a"))),
        ],
    );
    assert!(!effects.iter().any(|e| matches!(e, Effect::Wake(_))));
    let pane = model.pane(&p("/a")).unwrap();
    assert_eq!(pane.state, PaneState::Exited(Code::Exit(1)));
    assert!(pane.parser.screen().contents().contains("hello"));
    let (model, effects) = feed(model, [key('x')]);
    assert_eq!(sends(&effects), vec![]);
    assert!(
        !calls(&effects)
            .iter()
            .any(|op| matches!(op, Op::Resize { .. }))
    );
    assert!(model.pane(&p("/a")).is_some());
}

#[test]
fn saved_shows_and_runs() {
    let (model, effects) = showing(&[("/a", Status::Saved)]);
    assert!(!calls(&effects).contains(&Op::Attach(p("/a"))));
    assert_eq!(model.pane(&p("/a")).unwrap().state, PaneState::Saved);
    // The saved pane shows its command.
    assert_eq!(model.tree()[&p("/a")].command, sh());
    let area = area_of(&model, &p("/a"));
    let (_, effects) = feed(model, [prefix(), key('r')]);
    assert_eq!(
        calls(&effects),
        vec![Op::Run {
            path: p("/a"),
            size: Some(area)
        }]
    );
}

#[test]
fn restarted_path_is_attached_again() {
    let (model, effects) = showing(&[("/a", Status::Exited(Code::Exit(0)))]);
    assert!(calls(&effects).contains(&Op::Attach(p("/a"))));
    let (model, _) = feed(
        model,
        [Input::Output(p("/a"), Output::Exited(Code::Exit(0)))],
    );
    let (model, effects) = feed(model, [changed("/a", RUNNING)]);
    assert!(calls(&effects).contains(&Op::Attach(p("/a"))));
    assert_eq!(model.pane(&p("/a")).unwrap().state, PaneState::Live);
}

#[test]
fn end_removes_the_pane() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING)]);
    let (model, effects) = feed(model, [Input::Watched(Event::Ended(p("/a")))]);
    assert!(model.pane(&p("/a")).is_none());
    assert_eq!(drawn(&model), vec![p("/b")]);
    assert!(effects.contains(&Effect::Detach(p("/a"))));
}

fn wakes(effects: &[Effect]) -> Vec<u64> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Wake(ms) => Some(*ms),
            _ => None,
        })
        .collect()
}

#[test]
fn ended_attach_is_made_again() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let attach = Op::Attach(p("/a"));
    let mut model = model;
    let mut now = 1000;
    for wait in [100, 200, 400, 800, 1600, 3200, 5000, 5000] {
        let (m, effects) = feed(model, [Input::Lost(Held::Attach(p("/a")))]);
        // A loss first asks the time, then waits from it.
        assert_eq!(wakes(&effects), vec![0]);
        assert_eq!(m.pane(&p("/a")).unwrap().state, PaneState::Stale);
        let (m, armed) = feed(m, [Input::Tick(now)]);
        assert_eq!(wakes(&armed), vec![wait]);
        let (m, early) = feed(m, [Input::Tick(now + wait - 1)]);
        assert!(!calls(&early).contains(&attach));
        now += wait;
        let due;
        (model, due) = feed(m, [Input::Tick(now)]);
        assert_eq!(calls(&due), vec![attach.clone()]);
    }
    // An attach that sends its screen starts the wait over.
    let (model, _) = feed(model, [screen("/a", sized(22, 80), b"")]);
    assert_eq!(model.pane(&p("/a")).unwrap().state, PaneState::Live);
    let (_, effects) = feed(
        model,
        [Input::Lost(Held::Attach(p("/a"))), Input::Tick(now + 5000)],
    );
    assert_eq!(wakes(&effects), vec![0, 100]);
}

/// Two losses after a long idle each wait their own time from when they are
/// learned, not from the last tick before the idle.
#[test]
fn simultaneous_losses_each_wait_their_own() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, _) = feed(model, [Input::Tick(0)]);
    // The tree watch has failed twice before: its next wait is 400.
    let (model, _) = feed(
        model,
        [
            Input::Lost(Held::Tree),
            Input::Tick(10),
            Input::Tick(110),
            Input::Lost(Held::Tree),
            Input::Tick(120),
            Input::Tick(320),
        ],
    );
    let (model, _) = feed(model, [Input::Lost(Held::Tree), Input::Tick(330)]);
    let (model, _) = feed(model, [Input::Tick(730)]);
    // Long idle, then both lost at once.
    let (model, _) = feed(
        model,
        [Input::Lost(Held::Attach(p("/a"))), Input::Lost(Held::Tree)],
    );
    let (model, armed) = feed(model, [Input::Tick(100_000)]);
    let mut waits = wakes(&armed);
    waits.sort();
    assert_eq!(waits, vec![100, 800]);
    let (model, first) = feed(model, [Input::Tick(100_100)]);
    assert_eq!(calls(&first), vec![Op::Attach(p("/a"))]);
    let (_, second) = feed(model, [Input::Tick(100_800)]);
    assert_eq!(calls(&second), vec![Op::WatchTree]);
}

#[test]
fn ended_watch_is_made_again() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(model, [Input::Lost(Held::Tree), Input::Tick(0)]);
    assert_eq!(wakes(&effects), vec![0, 100]);
    let (model, effects) = feed(model, [Input::Tick(100)]);
    assert_eq!(calls(&effects), vec![Op::WatchTree]);
    // The tree is kept until the new watch is `Live`, then replaced whole.
    let (model, _) = feed(model, [changed("/b", RUNNING)]);
    assert_eq!(drawn(&model), vec![p("/a")]);
    let (model, _) = feed(model, [Input::Watched(Event::Live)]);
    assert_eq!(drawn(&model), vec![p("/b")]);

    let (model, effects) = feed(model, [Input::Lost(Held::View), Input::Tick(150)]);
    assert_eq!(wakes(&effects), vec![0, 100]);
    let (model, effects) = feed(model, [Input::Tick(250)]);
    assert_eq!(calls(&effects), vec![Op::WatchView]);
    let (model, effects) = feed(
        model,
        [
            Input::Answer(Op::WatchView, Reply::Failed("down".into())),
            Input::Tick(260),
        ],
    );
    assert_eq!(wakes(&effects), vec![0, 200]);
    let (_, effects) = feed(model, [Input::Tick(460)]);
    assert_eq!(calls(&effects), vec![Op::WatchView]);
}

/// A watch lost or failed says so at the foot until it is back, and says why
/// when the edges say why.
#[test]
fn a_lost_watch_shows_until_it_is_back() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, _) = feed(model, [Input::Lost(Held::Tree)]);
    assert_eq!(model.error(), Some("cannot reach workspaces; retrying"));
    // A key does not clear it, though it clears any other message.
    let (model, _) = feed(model, [key('x')]);
    assert_eq!(model.error(), Some("cannot reach workspaces; retrying"));
    let (model, _) = feed(model, [Input::Watched(Event::Live)]);
    assert_eq!(model.error(), None);

    let (model, _) = feed(
        model,
        [Input::Answer(Op::WatchView, Reply::Failed("down".into()))],
    );
    assert_eq!(model.error(), Some("cannot reach the mux: down; retrying"));
    // Another stream coming back leaves it.
    let (model, _) = feed(model, [Input::Watched(Event::Live)]);
    assert_eq!(model.error(), Some("cannot reach the mux: down; retrying"));
    let (model, _) = feed(model, [viewed(&["/"])]);
    assert_eq!(model.error(), None);

    // A refusal shown at the foot is not cleared by a watch coming back.
    let refused = Input::Answer(Op::Close(p("/")), Reply::Refused("OutOfReach".into()));
    let (model, _) = feed(model, [refused, viewed(&["/"])]);
    assert_eq!(model.error(), Some("close / was refused: OutOfReach"));
}

/// An `open` answered with what is not a view changes nothing, and says so.
#[test]
fn an_open_answer_that_is_not_a_view_is_shown() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let answer = Reply::Value(serde_json::json!({"tabs": 5}));
    let (model, _) = feed(model, [Input::Answer(Op::Open(p("/a")), answer)]);
    assert_eq!(model.shown(), Some(&p("/")));
    let error = model.error().expect("a message at the foot");
    assert!(
        error.starts_with("open a answered what is not a view"),
        "{error}"
    );
}

/// An `open`'s answer never rolls the view back: a newer view watched first
/// is kept, and the opened tab shows once a watched view holds it.
#[test]
fn an_open_answer_keeps_a_newer_view() {
    let (model, _) = showing(&[("/y", RUNNING), ("/z", RUNNING)]);
    let older = serde_json::json!({ "tabs": [{"path": "/"}, {"path": "/y"}] });
    let (model, _) = feed(
        model,
        [
            viewed(&["/", "/y", "/z"]),
            Input::Answer(Op::Open(p("/y")), Reply::Value(older.clone())),
        ],
    );
    assert_eq!(model.view().paths(), [&p("/"), &p("/y"), &p("/z")]);
    assert_eq!(model.shown(), Some(&p("/y")));

    // The answer first: the tab shows when the watch brings it.
    let (model, _) = showing(&[("/y", RUNNING)]);
    let (model, _) = feed(
        model,
        [Input::Answer(Op::Open(p("/y")), Reply::Value(older))],
    );
    assert_eq!(model.view().paths(), [&p("/")]);
    assert_eq!(model.shown(), Some(&p("/")));
    let (model, _) = feed(model, [viewed(&["/", "/y"])]);
    assert_eq!(model.shown(), Some(&p("/y")));
}

/// A workspaces refusal, by the name workspaces' own contract gives it.
fn refused(why: workspaces::Refused) -> Reply {
    match workspaces::calls::fault(workspaces::Error::Refused(why)) {
        wire::Fault::Refused { name, .. } => Reply::Refused(name),
        other => panic!("a refusal is not {other:?}"),
    }
}

/// The refusals the frontend acts on are told apart by workspaces' names for
/// them: `NotRunning` of an attach draws the pane saved, and `Unknown` of an
/// end takes the process as ended.
#[test]
fn workspaces_refusals_go_by_its_names() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING)]);
    let (model, _) = feed(
        model,
        [
            Input::Answer(
                Op::Attach(p("/a")),
                refused(workspaces::Refused::NotRunning),
            ),
            Input::Answer(Op::End(p("/b")), refused(workspaces::Refused::Unknown)),
        ],
    );
    let pane = model.pane(&p("/a")).expect("a pane");
    assert_eq!(pane.state, PaneState::Saved);
    assert!(
        !model.tree().contains_key(&p("/b")),
        "an unknown process stays"
    );
    assert_eq!(model.error(), None);
}

/// `Unknown` of an attach, send or resize may be a path a start, run or
/// cleanup has claimed: the process stays, its tab with it, and its attach is
/// made again while it runs.
#[test]
fn a_claimed_process_stays() {
    let inputs = [
        viewed(&["/api", "/"]),
        session("/api"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    let unknown = refused(workspaces::Refused::Unknown);
    let send = Op::Send {
        path: p("/api"),
        bytes: b"x".to_vec(),
    };
    let (model, effects) = feed(
        model,
        [
            Input::Answer(send, unknown.clone()),
            Input::Answer(Op::Attach(p("/api")), unknown),
        ],
    );
    assert!(model.tree().contains_key(&p("/api")));
    assert_eq!(model.shown(), Some(&p("/api")));
    assert_eq!(closes(&effects), 0);
    let pane = model.pane(&p("/api")).expect("a pane");
    assert_eq!(pane.state, PaneState::Stale, "its attach is made again");
    assert!(effects.contains(&Effect::Wake(0)));
}

/// Once a node is gone, its name is still its label: the next pane in label
/// order takes focus, and a failure names it by its label.
#[test]
fn a_gone_node_keeps_its_label() {
    let wide = TermSize {
        rows: 24,
        cols: 120,
    };
    let mut inputs = vec![viewed(&["/"])];
    inputs.extend([
        relabelled("/k9", "a"),
        relabelled("/k1", "b"),
        relabelled("/k5", "c"),
    ]);
    inputs.push(Input::Watched(Event::Live));
    let model = start("main", false, wide, opened())
        .expect("a view starts")
        .0;
    let (model, _) = feed(model, inputs);
    let (model, _) = feed(model, [prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/k1")));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/k1")))]);
    assert_eq!(model.focus(), Some(&p("/k5")), "c, after b");
    let failed = Input::Answer(Op::Close(p("/k1")), Reply::Failed("no mux".into()));
    let (model, _) = feed(model, [failed]);
    let error = model.error().expect("a failure at the foot");
    assert!(error.starts_with("close b failed"), "{error}");
}

fn resizes(effects: &[Effect]) -> Vec<Op> {
    calls(effects)
        .into_iter()
        .filter(|op| matches!(op, Op::Resize { .. }))
        .collect()
}

/// An answer to a resize never sends it again, so a daemon that is down is
/// not asked in a loop.
#[test]
fn a_failed_resize_is_not_resent() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let area = area_of(&model, &p("/a"));
    let (model, _) = feed(model, [screen("/a", sized(10, 10), b"")]);
    let (model, effects) = feed(model, [key('x')]);
    let asked = Op::Resize {
        path: p("/a"),
        size: area,
    };
    assert_eq!(resizes(&effects), vec![asked.clone()]);
    for reply in [
        Reply::Failed("down".into()),
        Reply::Refused("NotRunning".into()),
        Reply::Value(serde_json::Value::Null),
    ] {
        let (_, effects) = feed(
            model_after(&[("/a", RUNNING)], sized(10, 10)),
            [Input::Answer(asked.clone(), reply)],
        );
        assert_eq!(resizes(&effects), vec![]);
    }
    let (model, effects) = feed(
        model,
        [Input::Answer(asked.clone(), Reply::Failed("down".into()))],
    );
    assert_eq!(resizes(&effects), vec![]);
    // A size asked is not asked again until the process answers with one.
    let (model, effects) = feed(model, [key('y')]);
    assert_eq!(resizes(&effects), vec![]);
    let (_, effects) = feed(
        model,
        [
            Input::Output(p("/a"), Output::Resized(sized(10, 10))),
            key('z'),
        ],
    );
    assert_eq!(resizes(&effects), vec![asked]);
}

/// A frontend showing `/` with these processes, each copy at `size`, after
/// one key has asked their resizes.
fn model_after(procs: &[(&str, Status)], size: Size) -> Model {
    let (mut model, _) = showing(procs);
    for (path, _) in procs {
        (model, _) = feed(model, [screen(path, size, b"")]);
    }
    feed(model, [key('x')]).0
}

/// A frontend not in use leaves sizes to the one that is: a resize by another
/// frontend, then an event that does not change this one's layout, resizes
/// nothing.
#[test]
fn an_idle_frontend_resizes_nothing() {
    let (model, _) = feed(
        begun(),
        [viewed(&["/", "/y"])]
            .into_iter()
            .chain(tree(&[("/a", RUNNING)])),
    );
    let (model, _) = feed(model, [screen("/a", sized(22, 80), b"")]);
    let (model, effects) = feed(
        model,
        [
            Input::Output(p("/a"), Output::Resized(sized(9, 30))),
            changed("/a", RUNNING),
            Input::Viewed(
                serde_json::from_value(
                    serde_json::json!({"tabs": [{"path": "/"}, {"path": "/y"}, {"path": "/z"}]}),
                )
                .expect("a view"),
            ),
            Input::Answer(Op::Open(p("/z")), Reply::Failed("down".into())),
        ],
    );
    assert_eq!(resizes(&effects), vec![]);
    // The user typing makes it the frontend in use again.
    let (_, effects) = feed(model, [key('x')]);
    assert_eq!(resizes(&effects).len(), 1);
}

/// An attach's `Exited` that arrives before the tree's is not a restart.
#[test]
fn an_exit_seen_first_by_the_attach_keeps_the_pane() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(
        model,
        [
            screen("/a", sized(22, 80), b""),
            Input::Output(p("/a"), Output::Bytes(b"bye".to_vec())),
            Input::Output(p("/a"), Output::Exited(Code::Exit(2))),
            key('x'),
            changed("/a", Status::Exited(Code::Exit(2))),
        ],
    );
    assert!(!calls(&effects).contains(&Op::Attach(p("/a"))));
    assert_eq!(resizes(&effects), vec![]);
    let pane = model.pane(&p("/a")).expect("a pane");
    assert_eq!(pane.state, PaneState::Exited(Code::Exit(2)));
    assert!(pane.parser.screen().contents().contains("bye"));
}

/// A start refused leaves nothing pending, so a later process at its path
/// does not take focus.
#[test]
fn a_refused_start_is_not_pending() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('s')];
    inputs.extend("b sh".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    let start = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Start { .. }))
        .expect("a start");
    let (model, _) = feed(
        model,
        [Input::Answer(start, Reply::Refused("Taken".into()))],
    );
    assert_eq!(model.pending(), None);
    let (model, _) = feed(model, [changed("/b", RUNNING)]);
    assert_eq!(model.focus(), Some(&p("/a")));
}

#[test]
fn mismatch_exits_saying_why() {
    let (_, effects) = feed(begun(), [Input::Mismatched]);
    let [Effect::Exit(Some(why))] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(why.contains("another build"), "{why}");
    assert!(why.contains("restart"), "{why}");
}

#[test]
fn quit_exits_and_ends_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (_, effects) = feed(model, [prefix(), key('q')]);
    assert!(effects.contains(&Effect::Exit(None)));
    assert!(!calls(&effects).iter().any(|op| matches!(op, Op::End(_))));
}

#[test]
fn frontend_never_answers_a_query() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, _) = feed(model, [screen("/a", sized(22, 80), b"")]);
    let queries = b"\x1b[c\x1b[6n\x1b[>0q\x1b[5n".to_vec();
    let (_, effects) = feed(model, [Input::Output(p("/a"), Output::Bytes(queries))]);
    assert_eq!(sends(&effects), vec![]);
}

/// A frontend on a terminal of `term` showing `/` with these processes.
fn showing_on(term: TermSize, procs: &[(&str, Status)]) -> (Model, Vec<Effect>) {
    let mut inputs = vec![viewed(&["/"])];
    inputs.extend(tree(procs));
    feed(
        start("main", false, term, opened())
            .expect("a view starts")
            .0,
        inputs,
    )
}

/// The size each start, run and resize in `effects` asks; `None` is a start
/// or run with no size.
fn sizes_asked(effects: &[Effect]) -> Vec<Option<Size>> {
    calls(effects)
        .into_iter()
        .filter_map(|op| match op {
            Op::Start { size, .. } | Op::Run { size, .. } => Some(size),
            Op::Resize { size, .. } => Some(Some(size)),
            _ => None,
        })
        .collect()
}

/// An area past workspaces' bounds asks a size clamped to them: its process
/// is resized, started and run at the bound, and a copy at the bound is not
/// resized again.
#[test]
fn an_area_past_the_bounds_asks_the_bound() {
    let huge = TermSize {
        rows: 2000,
        cols: 3000,
    };
    let bound = sized(MAX_ROWS, MAX_COLS);
    let (model, effects) = showing_on(huge, &[("/a", RUNNING)]);
    assert_eq!(sizes_asked(&effects), vec![Some(bound)]);
    let (model, effects) = feed(model, [screen("/a", bound, b""), key('x')]);
    assert_eq!(sizes_asked(&effects), vec![]);

    let mut inputs = vec![prefix(), key('s')];
    inputs.extend("b sh".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (_, effects) = feed(model, inputs);
    let [Some(started)] = sizes_asked(&effects)[..] else {
        panic!("{effects:?}")
    };
    assert!(started.rows().get() <= MAX_ROWS && started.cols().get() <= MAX_COLS);

    let (model, _) = showing_on(huge, &[("/a", Status::Saved)]);
    let (_, effects) = feed(model, [prefix(), key('r')]);
    assert_eq!(sizes_asked(&effects), vec![Some(bound)]);
}

/// A terminal of no rows or columns still lays its processes out in an area
/// of a row and a column, so the frontend never asks a size of none.
#[test]
fn a_terminal_of_no_cells_asks_one_cell() {
    let none = TermSize { rows: 0, cols: 0 };
    let (model, effects) = showing_on(none, &[("/a", RUNNING)]);
    assert_eq!(sizes_asked(&effects), vec![Some(sized(1, 1))]);
    let (_, effects) = feed(model, [Input::Resized(TermSize { rows: 24, cols: 0 })]);
    assert_eq!(sizes_asked(&effects), vec![Some(sized(22, 1))]);
}

#[test]
fn a_tab_draws_its_own() {
    let procs = vec![
        viewed(&["/", "/api"]),
        changed("/board", RUNNING),
        session("/api"),
        changed("/api/tests", RUNNING),
        session("/web"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), procs);
    assert_eq!(drawn(&model), vec![p("/board")]);
    let (model, _) = feed(model, [prefix(), key('f'), prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/api")));
    assert_eq!(drawn(&model), vec![p("/api"), p("/api/tests")]);
}

#[test]
fn a_session_starts_in_its_project_with_its_folder_and_opens_its_tab() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('a')];
    inputs.extend("api".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let label = Label::parse("api").expect("a label");
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::SessionFolder(p("/g"), label), "/repo".into())
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    let start = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Start { .. }))
        .expect("a start");
    let Op::Start {
        parent,
        label,
        kind: Kind::Session,
        folder: Some(folder),
        ..
    } = &start
    else {
        unreachable!("{start:?}")
    };
    assert_eq!((parent, label.as_str()), (&p("/g"), "api"));
    assert_eq!(folder.as_path().display().to_string(), "/repo");
    let (model, effects) = feed(model, [Input::Answer(start, drew("/g/k3", Kind::Session))]);
    assert_eq!(model.pending(), Some(&p("/g/k3")));
    assert_eq!(calls(&effects), vec![Op::Open(p("/g/k3"))]);
    let opened_view = serde_json::json!({ "tabs": [{"path": "/"}, {"path": "/g/k3"}] });
    let answer = Input::Answer(Op::Open(p("/g/k3")), Reply::Value(opened_view));
    let (model, _) = feed(model, [answer, viewed(&["/", "/g/k3"]), session("/g/k3")]);
    assert_eq!(model.shown(), Some(&p("/g/k3")));
    assert_eq!(model.pending(), None);
}

/// A session goes in a project, so away from one it asks for one.
#[test]
fn a_session_away_from_a_project_starts_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(model, [prefix(), key('a')]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    assert!(model.error().is_some_and(|e| e.contains("project")));
}

#[test]
fn a_project_is_made_with_a_folder_and_opens_its_tab() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('w')];
    inputs.extend("godel".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let label = Label::parse("godel").expect("a label");
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::ProjectFolder(label.clone()), "/work".into())
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    let make = Op::Make {
        label,
        folder: opened(),
    };
    assert_eq!(calls(&effects), vec![make.clone()]);
    let made = serde_json::json!({"path": "/q7", "label": "godel", "folder": "/work"});
    let (model, effects) = feed(model, [Input::Answer(make, Reply::Value(made))]);
    assert_eq!(calls(&effects), vec![Op::Open(p("/q7"))]);
    assert_eq!(model.pending(), Some(&p("/q7")));
    let (model, _) = feed(model, [project("/q7", "godel")]);
    assert_eq!(model.pending(), None);
    assert_eq!(model.label_of(&p("/q7")), "godel");
}

#[test]
fn a_bad_session_name_starts_nothing() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let inputs = [prefix(), key('a'), key(' '), code(KeyCode::Enter)];
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    assert!(model.error().is_some_and(|e| e.contains("not a name")));
}

#[test]
fn a_refused_session_leaves_no_tab_and_no_pending() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let inputs = [
        prefix(),
        key('a'),
        key('s'),
        code(KeyCode::Enter),
        code(KeyCode::Enter),
    ];
    let (model, _) = feed(model, inputs);
    let refused = Reply::Refused("Taken".into());
    let (model, effects) = feed(model, [start_answered("/g/s", Kind::Session, refused)]);
    assert_eq!(model.pending(), None);
    assert_eq!(calls(&effects), vec![]);
    assert!(model.error().is_some_and(|e| e.contains("Taken")));
}

#[test]
fn a_gone_paths_tab_is_closed() {
    let inputs = [
        viewed(&["/", "/api"]),
        session("/api"),
        Input::Watched(Event::Live),
        prefix(),
        key('t'),
    ];
    let (model, _) = feed(begun(), inputs);
    assert_eq!(model.shown(), Some(&p("/api")));
    let (model, effects) = feed(model, [Input::Watched(Event::Ended(p("/api")))]);
    assert_eq!(calls(&effects), vec![Op::Close(p("/api"))]);
    assert_eq!(model.shown(), Some(&Path::root()));
    assert_eq!(model.tabs(), vec![&Path::root()]);
    // Once only, and another frontend's close first shows nothing.
    let (model, effects) = feed(model, [Input::Resized(TERM)]);
    assert_eq!(closes(&effects), 0);
    let no_tab = Input::Answer(Op::Close(p("/api")), Reply::Refused("NoTab".into()));
    let (model, _) = feed(model, [no_tab]);
    assert_eq!(model.error(), None);
}

/// A path missing at `Live` may be a saved session the daemon has not read
/// yet: its tab hides, stays in the view, and comes back with it.
#[test]
fn a_missing_paths_tab_stays_in_the_view() {
    let inputs = [viewed(&["/", "/api"]), Input::Watched(Event::Live)];
    let (model, effects) = feed(begun(), inputs);
    assert_eq!(closes(&effects), 0);
    assert_eq!(model.tabs(), vec![&Path::root()]);
    let (model, effects) = feed(model, [session("/api")]);
    assert_eq!(closes(&effects), 0);
    assert_eq!(model.tabs().len(), 2);
}

/// A second frontend can see the view before the tree holds the new session.
#[test]
fn a_view_ahead_of_the_tree_closes_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (_, effects) = feed(model, [viewed(&["/", "/s"])]);
    assert_eq!(closes(&effects), 0);
}

/// `Unknown` may be a dead holder's cleanup, and the process comes back saved.
#[test]
fn unknown_closes_no_tab() {
    let inputs = [
        viewed(&["/", "/api"]),
        session("/api"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    let unknown = Input::Answer(Op::Attach(p("/api")), Reply::Refused("Unknown".into()));
    let (_, effects) = feed(model, [unknown]);
    assert_eq!(closes(&effects), 0);
}

#[test]
fn a_failed_close_is_not_made_again_at_once() {
    let inputs = [
        viewed(&["/", "/api"]),
        session("/api"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/api")))]);
    let failed = Input::Answer(Op::Close(p("/api")), Reply::Failed("no mux".into()));
    let (_, effects) = feed(model, [failed]);
    assert_eq!(closes(&effects), 0);
}

#[test]
fn a_view_left_with_nothing_to_show_opens_the_root() {
    let inputs = [viewed(&["/gone"]), Input::Watched(Event::Live)];
    let (model, effects) = feed(begun(), inputs);
    assert_eq!(model.shown(), None);
    assert_eq!(calls(&effects), vec![Op::Open(Path::root())]);
    let (model, effects) = feed(model, [Input::Resized(TERM)]);
    assert_eq!(calls(&effects), vec![]);
    let (model, _) = feed(model, [viewed(&["/gone", "/"])]);
    assert_eq!(model.shown(), Some(&Path::root()));
    let (_, effects) = feed(model, [viewed(&[])]);
    assert_eq!(calls(&effects), vec![Op::Open(Path::root())]);
}

#[test]
fn a_refused_start_at_a_held_path_moves_no_focus() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING)]);
    assert_eq!(model.focus(), Some(&p("/a")));
    let mut inputs = vec![prefix(), key('s')];
    inputs.extend("b sh".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert_eq!(model.focus(), Some(&p("/a")));
    let start = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Start { .. }))
        .expect("a start");
    let (model, _) = feed(
        model,
        [Input::Answer(start, Reply::Refused("Taken".into()))],
    );
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(model.pending(), None);
}

#[test]
fn tabs_stay_until_the_tree_is_live() {
    let (model, effects) = feed(begun(), [viewed(&["/", "/api"])]);
    assert_eq!(closes(&effects), 0);
    assert_eq!(model.tabs().len(), 2);
    // From a watch's loss the tree is not trusted, so a tab it lacks stays.
    let (model, _) = feed(model, [Input::Watched(Event::Live)]);
    assert_eq!(model.tabs().len(), 1);
    let (model, _) = feed(model, [Input::Lost(Held::Tree)]);
    assert_eq!(model.tabs().len(), 2);
}

#[test]
fn a_pending_session_keeps_its_tab() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let inputs = [
        prefix(),
        key('a'),
        key('s'),
        code(KeyCode::Enter),
        code(KeyCode::Enter),
    ];
    let (model, _) = feed(model, inputs);
    let answer = start_answered("/g/s", Kind::Session, drew("/g/s", Kind::Session));
    let (model, _) = feed(model, [answer, viewed(&["/", "/g", "/g/s"])]);
    assert_eq!(model.tabs().len(), 3);
    let (model, _) = feed(model, [session("/g/s")]);
    assert_eq!(model.pending(), None);
    assert_eq!(model.tabs().len(), 3);
}

#[test]
fn the_selection_stays_on_a_row() {
    let (model, _) = showing(&[("/a", RUNNING), ("/b", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('p'), code(KeyCode::Up)]);
    assert_eq!(model.panel().selected, 2);
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/b")))]);
    assert_eq!(model.panel().selected, 1);
    assert_eq!(model.rows(), vec![Path::root(), p("/a")]);
}

#[test]
fn the_panel_opens_ends_and_leaves() {
    let inputs = vec![
        viewed(&["/"]),
        session("/api"),
        changed("/api/tests", RUNNING),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    // Enter on a plain process stays.
    let inputs = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::InPanel);
    // `e` asks how much goes.
    let (model, _) = feed(model, [code(KeyCode::Up), key('e')]);
    assert_eq!(
        model.mode(),
        &Mode::Confirm(vec![p("/api"), p("/api/tests")])
    );
    let (model, effects) = feed(model, [key('n'), prefix(), key('p'), code(KeyCode::Down)]);
    assert_eq!(calls(&effects), vec![]);
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![Op::Open(p("/api"))]);
    assert_eq!(model.mode(), &Mode::Work);
    let (model, _) = feed(model, [prefix(), key('p'), code(KeyCode::Esc)]);
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn fold_gives_the_panels_columns_back() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    assert_eq!(area_of(&model, &p("/a")).cols().get(), 56);
    let (model, _) = feed(model, [prefix(), key('f')]);
    assert_eq!(area_of(&model, &p("/a")).cols().get(), 80);
}

/// A view of `/` and `tab`, with `tab` arranged by `arrangement`.
fn arranged(tab: &str, arrangement: Option<Arrangement>) -> Input {
    let (root, tab) = (Path::root(), p(tab));
    let view = apply(&View::empty(), &root, &Change::Open(root.clone())).expect("opens");
    let view = apply(&view, &root, &Change::Open(tab.clone())).expect("opens");
    let change = Change::Arrange(tab, arrangement);
    Input::Viewed(apply(&view, &root, &change).expect("arranges"))
}

/// A frontend showing `/` of a view holding `view`, with these processes.
fn showing_view(view: Input, procs: &[(&str, Status)]) -> Model {
    let mut inputs = vec![view];
    inputs.extend(tree(procs));
    feed(begun(), inputs).0
}

/// The tab `/` of these processes, as the default draws it.
fn adopted(procs: &[&str]) -> Arrangement {
    let procs: Vec<Path> = procs.iter().map(|path| p(path)).collect();
    adopt(&Path::root(), &named(&procs))
}

fn hiding(procs: &[&str], pane: &str) -> Arrangement {
    hide(&adopted(procs), &p(pane))
}

fn right(arrangement: &Arrangement, pane: &str) -> Arrangement {
    move_pane(arrangement, &p(pane), Direction::Right)
}

fn arranges(effects: &[Effect]) -> Vec<(Path, Option<Arrangement>)> {
    calls(effects)
        .into_iter()
        .filter_map(|op| match op {
            Op::Arrange(tab, arrangement) => Some((tab, arrangement)),
            _ => None,
        })
        .collect()
}

fn answered(arrangement: &Arrangement, reply: Reply) -> Input {
    Input::Answer(Op::Arrange(Path::root(), Some(arrangement.clone())), reply)
}

fn stored() -> Reply {
    Reply::Value(serde_json::Value::Null)
}

const TWO: [(&str, Status); 2] = [("/a", RUNNING), ("/b", RUNNING)];
const THREE: [(&str, Status); 3] = [("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)];

#[test]
fn the_first_arrow_on_a_default_tab_stores_what_the_screen_shows() {
    let (model, _) = showing(&TWO);
    let (model, effects) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let moved = right(&adopted(&["/a", "/b"]), "/a");
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(moved))]);
    assert_eq!(sends(&effects), vec![]);
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
    assert_eq!(model.focus(), Some(&p("/a")));
}

#[test]
fn arrange_keys_reach_no_process() {
    let (mut model, _) = showing(&THREE);
    (model, _) = feed(model, [prefix(), key('m')]);
    let keys = [
        code(KeyCode::Up),
        code(KeyCode::Down),
        code(KeyCode::Left),
        code(KeyCode::Right),
        code(KeyCode::Enter),
        code(KeyCode::Backspace),
        prefix(),
        key('x'),
        key('f'),
        Input::Paste("hi".into()),
        key('h'),
        key('h'),
        key('d'),
    ];
    for input in keys {
        let effects;
        (model, effects) = feed(model, [input]);
        assert_eq!(sends(&effects), vec![]);
        assert_eq!(model.mode(), &Mode::Arrange);
    }
}

#[test]
fn d_puts_the_tab_back_to_its_default() {
    let moved = right(&adopted(&["/a", "/b"]), "/a");
    let model = showing_view(arranged("/", Some(moved)), &TWO);
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
    let (model, effects) = feed(model, [prefix(), key('m'), key('d')]);
    assert_eq!(arranges(&effects), vec![(Path::root(), None)]);
    assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
    assert_eq!(model.mode(), &Mode::Arrange);
}

/// The mux sends no view for a change that changes nothing, so none is made.
#[test]
fn a_change_of_nothing_is_not_sent() {
    let (model, _) = showing(&TWO);
    let (_, effects) = feed(model, [prefix(), key('m'), key('d')]);
    assert_eq!(calls(&effects), vec![]);
    // /a is at the left edge.
    let model = showing_view(arranged("/", Some(adopted(&["/a", "/b"]))), &TWO);
    let (_, effects) = feed(model, [prefix(), key('m'), code(KeyCode::Left)]);
    assert_eq!(calls(&effects), vec![]);
}

#[test]
fn an_arrow_at_the_edge_of_a_default_tab_stores_nothing() {
    let (model, _) = showing(&TWO);
    let (model, effects) = feed(model, [prefix(), key('m'), code(KeyCode::Left)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.arrangement(&Path::root()), None);
    // A root pane has nowhere to go.
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, effects) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.arrangement(&Path::root()), None);
}

#[test]
fn esc_leaves_arrange() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('m')]);
    assert_eq!(model.mode(), &Mode::Arrange);
    let (model, _) = feed(model, [code(KeyCode::Esc)]);
    assert_eq!(model.mode(), &Mode::Work);
    let (_, effects) = feed(model, [key('x')]);
    assert_eq!(sends(&effects), vec![(p("/a"), b"x".to_vec())]);
}

/// `/` of `/a` and `/b` with `/a` floating, as `f` floats it on `model`.
fn floating_a(model: &Model) -> Arrangement {
    float(&adopted(&["/a", "/b"]), &p("/a"), model.area())
}

#[test]
fn f_floats_then_tiles_the_focus() {
    let (model, _) = showing(&TWO);
    let (model, effects) = feed(model, [prefix(), key('m'), key('f')]);
    let floated = floating_a(&model);
    assert_eq!(
        arranges(&effects),
        vec![(Path::root(), Some(floated.clone()))]
    );
    assert_eq!(sends(&effects), vec![]);
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
    assert_eq!(model.layout().expect("a tab shown").floating, 1);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(model.mode(), &Mode::Arrange);

    let (model, effects) = feed(model, [key('f')]);
    let tiled = tile(&floated, &p("/a"));
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(tiled))]);
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
    assert_eq!(model.layout().expect("a tab shown").floating, 0);
    assert_eq!(model.focus(), Some(&p("/a")));
}

#[test]
fn a_float_gets_its_inside_as_its_size() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(
        model,
        [
            screen("/a", sized(22, 28), b""),
            screen("/b", sized(22, 28), b""),
            prefix(),
            key('m'),
        ],
    );
    let (model, effects) = feed(model, [key('f')]);
    assert_eq!(area_of(&model, &p("/a")), sized(11, 28));
    assert!(calls(&effects).contains(&Op::Resize {
        path: p("/a"),
        size: sized(11, 28),
    }));
    assert!(calls(&effects).contains(&Op::Resize {
        path: p("/b"),
        size: sized(22, 56),
    }));
}

#[test]
fn a_float_takes_keys_and_focus_like_any_pane() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('m'), key('f'), code(KeyCode::Esc)]);
    assert_eq!(model.layout().expect("a tab shown").floating, 1);
    let (model, effects) = feed(model, [key('x')]);
    assert_eq!(sends(&effects), vec![(p("/a"), b"x".to_vec())]);

    let (model, _) = feed(model, [prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/b")));
    let (model, _) = feed(model, [prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/a")));
}

#[test]
fn arrows_nudge_a_float_and_move_a_tile() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('m'), key('f')]);
    let floated = floating_a(&model);
    let (model, effects) = feed(model, [code(KeyCode::Down)]);
    let nudged = nudge(&floated, &p("/a"), Direction::Down, model.area());
    assert_ne!(nudged, floated);
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(nudged))]);
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
}

#[test]
fn an_arrow_at_the_edge_of_a_float_stores_nothing() {
    let (model, _) = showing(&TWO);
    // The float stored already at the top edge, just inside the border: nudging
    // it up again moves it nowhere, so there is nothing to store.
    let mut edge = floating_a(&model);
    for float in &mut edge.floating {
        float.row = 1;
    }
    let model = showing_view(arranged("/", Some(edge.clone())), &TWO);
    assert_eq!(model.arrangement(&Path::root()), Some(&edge));
    let (model, _) = feed(model, [prefix(), key('m')]);
    assert!(edge.floating.iter().any(|f| f.path == p("/a")));
    assert_eq!(model.focus(), Some(&p("/a")));
    let (_, effects) = feed(model, [code(KeyCode::Up)]);
    assert_eq!(arranges(&effects), vec![]);
}

#[test]
fn a_hidden_pane_is_not_attached() {
    let (model, _) = showing(&TWO);
    let (model, effects) = feed(model, [prefix(), key('m'), key('h')]);
    let hidden = hiding(&["/a", "/b"], "/a");
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(hidden))]);
    assert!(effects.contains(&Effect::Detach(p("/a"))));
    assert_eq!(drawn(&model), vec![p("/b")]);
    assert_eq!(model.focus(), Some(&p("/b")));
    assert_eq!(model.mode(), &Mode::Arrange);
}

#[test]
fn a_hidden_pane_comes_back_from_the_panel() {
    let hidden = hiding(&["/a", "/b"], "/b");
    let inputs = std::iter::once(arranged("/", Some(hidden.clone()))).chain(tree(&TWO));
    let (model, effects) = feed(begun(), inputs);
    assert!(!calls(&effects).contains(&Op::Attach(p("/b"))));
    assert_eq!(drawn(&model), vec![p("/a")]);
    let keys = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, keys);
    let back = beside(&hidden, Some(&p("/a")), &p("/b"));
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(back))]);
    assert!(calls(&effects).contains(&Op::Attach(p("/b"))));
    assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(model.mode(), &Mode::Work);
}

/// `/` shown, with `/api` a tab that hides `hidden`.
fn api_hiding(hidden: &str) -> (Arrangement, Model) {
    let live = [p("/api"), p("/api/tests")];
    let arrangement = hide(&adopt(&p("/api"), &named(&live)), &p(hidden));
    let inputs = vec![
        arranged("/api", Some(arrangement.clone())),
        session("/api"),
        changed("/api/tests", RUNNING),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    (arrangement, model)
}

#[test]
fn a_hidden_session_comes_back_from_its_row() {
    let (_, model) = api_hiding("/api");
    assert_eq!(model.shown(), Some(&Path::root()));
    // From another tab its row opens, as a session's does.
    let keys = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (_, effects) = feed(model, keys);
    assert_eq!(calls(&effects), vec![Op::Open(p("/api"))]);

    let (arrangement, model) = api_hiding("/api");
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/api")));
    assert_eq!(drawn(&model), vec![p("/api/tests")]);
    let (model, effects) = feed(model, [prefix(), key('p'), code(KeyCode::Enter)]);
    let back = beside(&arrangement, Some(&p("/api/tests")), &p("/api"));
    assert_eq!(arranges(&effects), vec![(p("/api"), Some(back))]);
    assert!(!calls(&effects).contains(&Op::Open(p("/api"))));
    assert_eq!(drawn(&model).len(), 2);
}

#[test]
fn a_hidden_process_comes_back_only_in_the_tab_shown() {
    let (_, model) = api_hiding("/api/tests");
    let keys = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, keys);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::InPanel);
}

#[test]
fn a_hidden_pane_comes_back_at_the_end_with_nothing_in_focus() {
    let all = Arrangement {
        hidden: vec![p("/a"), p("/b")],
        ..Arrangement::default()
    };
    let model = showing_view(arranged("/", Some(all.clone())), &TWO);
    assert_eq!(model.focus(), None);
    let keys = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, keys);
    let back = Arrangement {
        tiled: Some(Split::Pane(p("/a"))),
        floating: vec![],
        hidden: vec![p("/b")],
    };
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(back))]);
    assert_eq!(model.focus(), Some(&p("/a")));
}

/// The focus is a float, so no tile is in focus: the pane comes back at the end
/// of what is tiled. (A tab never has a tile and no focus at all: a drawn pane
/// is always in focus.)
#[test]
fn a_hidden_pane_comes_back_at_the_end_when_no_tile_is_in_focus() {
    let size = |n| std::num::NonZeroU16::new(n).expect("non-zero");
    let stored = Arrangement {
        tiled: Some(Split::Pane(p("/b"))),
        floating: vec![Float {
            path: p("/a"),
            row: 1,
            col: 1,
            rows: size(5),
            cols: size(10),
        }],
        hidden: vec![p("/c")],
    };
    let three = [("/a", RUNNING), ("/b", RUNNING), ("/c", RUNNING)];
    let model = showing_view(arranged("/", Some(stored.clone())), &three);
    assert_eq!(model.focus(), Some(&p("/a")));
    let keys = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (_, effects) = feed(model, keys);
    let back = Arrangement {
        tiled: Some(Split::Across(vec![
            (Weight::MIN, Split::Pane(p("/b"))),
            (Weight::MIN, Split::Pane(p("/c"))),
        ])),
        hidden: vec![],
        ..stored
    };
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(back))]);
}

/// The keys that start `name` running `sh` from the foot.
fn starting(name: char) -> Vec<Input> {
    let mut inputs = vec![prefix(), key('s'), key(name), key(' '), key('s')];
    inputs.extend([key('h'), code(KeyCode::Enter)]);
    inputs
}

#[test]
fn a_process_started_in_an_arranged_tab_goes_beside_the_focus() {
    let tiled = adopted(&["/a", "/b"]);
    let model = showing_view(arranged("/", Some(tiled.clone())), &TWO);
    let (model, _) = feed(model, [prefix(), key('f')]);
    let (model, effects) = feed(model, starting('c'));
    assert_eq!(arranges(&effects), vec![]);
    let size = calls(&effects).into_iter().find_map(|op| match op {
        Op::Start { size, .. } => size,
        _ => None,
    });
    let answer = start_answered("/c", Kind::Plain, drew("/c", Kind::Plain));
    let (model, _) = feed(model, [answer]);
    let (model, effects) = feed(model, [changed("/c", RUNNING)]);
    let placed = beside(&tiled, Some(&p("/a")), &p("/c"));
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(placed))]);
    assert_eq!(drawn(&model), vec![p("/a"), p("/c"), p("/b")]);
    assert_eq!(model.focus(), Some(&p("/c")));
    assert_eq!(size, Some(area_of(&model, &p("/c"))));
}

#[test]
fn a_process_started_in_a_default_tab_stores_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let (model, _) = feed(model, starting('c'));
    let (_, effects) = feed(model, [changed("/c", RUNNING)]);
    assert_eq!(arranges(&effects), vec![]);
}

#[test]
fn another_screens_process_is_stored_at_the_next_arrange() {
    let tiled = adopted(&["/a", "/b"]);
    let model = showing_view(arranged("/", Some(tiled.clone())), &TWO);
    let (model, effects) = feed(model, [prefix(), key('f'), changed("/c", RUNNING)]);
    assert_eq!(arranges(&effects), vec![]);
    assert_eq!(drawn(&model), vec![p("/a"), p("/b"), p("/c")]);
    let (_, effects) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let all = [p("/a"), p("/b"), p("/c")];
    let moved = right(&settle(&tiled, &Path::root(), &named(&all)), "/a");
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(moved))]);
}

/// A process started in one tab, and the user moves to an arranged tab before it
/// arrives: it is not placed in the tab it was not started in.
#[test]
fn a_process_that_arrives_after_a_tab_switch_is_not_stored_in_the_new_tab() {
    let (root, side) = (Path::root(), p("/s"));
    let view = apply(&View::empty(), &root, &Change::Open(root.clone())).expect("opens");
    let view = apply(&view, &root, &Change::Open(side.clone())).expect("opens");
    let arrangement = adopt(&side, &named(&[p("/s/x"), p("/s/y")]));
    let change = Change::Arrange(side.clone(), Some(arrangement));
    let view = apply(&view, &root, &change).expect("arranges");
    let mut inputs = vec![Input::Viewed(view)];
    inputs.extend(tree(&[
        ("/s", RUNNING),
        ("/s/x", RUNNING),
        ("/s/y", RUNNING),
    ]));
    let (model, _) = feed(begun(), inputs);
    let (model, _) = feed(model, starting('c'));
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&side));
    let (model, effects) = feed(model, [changed("/c", RUNNING)]);
    assert_eq!(arranges(&effects), vec![]);
    assert_eq!(drawn(&model), vec![p("/s/x"), p("/s/y")]);
}

#[test]
fn a_path_gone_from_the_tree_is_not_stored_again() {
    let model = showing_view(
        arranged("/", Some(adopted(&["/a", "/b"]))),
        &[("/a", RUNNING)],
    );
    let (_, effects) = feed(model, [prefix(), key('m'), key('h')]);
    let hidden = hiding(&["/a"], "/a");
    assert_eq!(arranges(&effects), vec![(Path::root(), Some(hidden))]);
}

/// Two arrows, no view between, and the views of each arriving in turn.
#[test]
fn quick_moves_build_on_each_other() {
    let (model, _) = showing(&THREE);
    let arrows = [code(KeyCode::Right), code(KeyCode::Right)];
    let (model, _) = feed(model, [prefix(), key('f'), prefix(), key('m')]);
    let (model, effects) = feed(model, arrows);
    let once = right(&adopted(&["/a", "/b", "/c"]), "/a");
    let twice = right(&once, "/a");
    let made = vec![
        (Path::root(), Some(once.clone())),
        (Path::root(), Some(twice.clone())),
    ];
    assert_eq!(arranges(&effects), made);
    assert_eq!(drawn(&model), vec![p("/b"), p("/c"), p("/a")]);
    let (model, _) = feed(model, [arranged("/", Some(once))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    // The view holds it, so what the view says next stands.
    let (model, _) = feed(model, [arranged("/", Some(twice.clone()))]);
    let elsewhere = right(&twice, "/b");
    let (model, _) = feed(model, [arranged("/", Some(elsewhere.clone()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&elsewhere));
}

#[test]
fn a_failed_arrange_goes_back_to_the_view() {
    for reply in [
        Reply::Refused("BadArrangement".into()),
        Reply::Failed("no mux".into()),
    ] {
        let (model, _) = showing(&TWO);
        let (model, _) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
        assert_eq!(drawn(&model), vec![p("/b"), p("/a")]);
        let moved = right(&adopted(&["/a", "/b"]), "/a");
        let (model, _) = feed(model, [answered(&moved, reply)]);
        assert_eq!(model.arrangement(&Path::root()), None);
        assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
        let error = model.error().expect("a message at the foot");
        assert!(error.starts_with("arrange / "), "{error}");
    }
}

/// Only the newest call failing goes back: a newer one is still on its way.
#[test]
fn a_failed_arrange_keeps_a_newer_one() {
    let (model, _) = showing(&THREE);
    let arrows = [code(KeyCode::Right), code(KeyCode::Right)];
    let (model, _) = feed(model, [prefix(), key('m')]);
    let (model, _) = feed(model, arrows);
    let once = right(&adopted(&["/a", "/b", "/c"]), "/a");
    let twice = right(&once, "/a");
    let (model, _) = feed(model, [answered(&once, Reply::Failed("no mux".into()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    let (model, _) = feed(model, [answered(&twice, Reply::Failed("no mux".into()))]);
    assert_eq!(model.arrangement(&Path::root()), None);
}

/// A view that arrives while the call is out may be from after it, and the
/// watch can skip a value: a watcher that falls behind has its stream ended,
/// and the watch made again sends only the view then. So once the calls are
/// all answered that view stands, and the next key builds on it.
#[test]
fn a_view_that_skips_an_arrange_stands() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let moved = right(&adopted(&["/a", "/b"]), "/a");
    let elsewhere = hiding(&["/a", "/b"], "/b");
    // Not answered yet: this view may be from before the call.
    let (model, _) = feed(model, [arranged("/", Some(elsewhere.clone()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&moved));
    let (model, _) = feed(model, [answered(&moved, stored())]);
    assert_eq!(model.arrangement(&Path::root()), Some(&elsewhere));
    assert_eq!(drawn(&model), vec![p("/a")]);
}

/// An answer with no view since the call says nothing of the view: the ask
/// stands until one comes.
#[test]
fn an_answer_with_no_view_since_keeps_the_ask() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let moved = right(&adopted(&["/a", "/b"]), "/a");
    let (model, _) = feed(model, [answered(&moved, stored())]);
    assert_eq!(model.arrangement(&Path::root()), Some(&moved));
}

/// A view of this frontend's older value, with a newer call out: the newer
/// ask stands while any call remains.
#[test]
fn a_view_of_an_older_arrange_keeps_the_newer_while_calls_remain() {
    let (model, _) = showing(&THREE);
    let (model, _) = feed(model, [prefix(), key('m')]);
    let (model, _) = feed(model, [code(KeyCode::Right), code(KeyCode::Right)]);
    let once = right(&adopted(&["/a", "/b", "/c"]), "/a");
    let twice = right(&once, "/a");
    let (model, _) = feed(model, [arranged("/", Some(once.clone()))]);
    let (model, _) = feed(model, [answered(&once, stored())]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    let (model, _) = feed(model, [arranged("/", Some(twice.clone()))]);
    let (model, _) = feed(model, [answered(&twice, stored())]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
}

/// A view that came before the newest call cannot be from after it, and that
/// call's own view is still to come.
#[test]
fn a_view_before_a_newer_arrange_does_not_end_it() {
    let (model, _) = showing(&THREE);
    let (model, _) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let once = right(&adopted(&["/a", "/b", "/c"]), "/a");
    let elsewhere = hiding(&["/a", "/b", "/c"], "/b");
    let (model, _) = feed(model, [arranged("/", Some(elsewhere))]);
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    let twice = right(&once, "/a");
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    let (model, _) = feed(model, [answered(&once, stored())]);
    let (model, _) = feed(model, [answered(&twice, stored())]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
}

/// The value left, then the value back: the first answer is not the newest's.
#[test]
fn an_older_answer_of_the_same_value_is_not_the_newest() {
    let tiled = adopted(&["/a", "/b"]);
    let model = showing_view(arranged("/", Some(right(&tiled, "/a"))), &TWO);
    let (model, _) = feed(model, [prefix(), key('m'), key('d')]);
    let keys = [code(KeyCode::Right), key('d')];
    let (model, _) = feed(model, keys);
    let answer = Input::Answer(Op::Arrange(Path::root(), None), stored());
    let (model, _) = feed(model, [answer]);
    let (model, _) = feed(model, [arranged("/", Some(tiled))]);
    assert_eq!(model.arrangement(&Path::root()), None);
}

#[test]
fn a_view_that_holds_the_arrange_before_its_answer_ends_it() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('m'), code(KeyCode::Right)]);
    let moved = right(&adopted(&["/a", "/b"]), "/a");
    // A view without it leaves the ask standing.
    let elsewhere = hiding(&["/a", "/b"], "/b");
    let (model, _) = feed(model, [arranged("/", Some(elsewhere))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&moved));
    let (model, _) = feed(model, [arranged("/", Some(moved.clone()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&moved));
    // The call is not answered yet, but the view held it: the ask is over,
    // so the next view stands at once.
    let (model, _) = feed(model, [arranged("/", None)]);
    assert_eq!(model.arrangement(&Path::root()), None);
    let (model, _) = feed(model, [answered(&moved, stored())]);
    assert_eq!(model.arrangement(&Path::root()), None);
}

#[test]
fn arrange_opens_with_nothing_in_focus() {
    let (model, _) = showing(&[]);
    assert_eq!(model.focus(), None);
    let keys = [prefix(), key('m'), code(KeyCode::Left), key('h')];
    let (model, effects) = feed(model, keys);
    assert_eq!(model.mode(), &Mode::Arrange);
    assert_eq!(calls(&effects), vec![]);

    let all = Arrangement {
        hidden: vec![p("/a")],
        ..Arrangement::default()
    };
    let model = showing_view(arranged("/", Some(all)), &[("/a", RUNNING)]);
    assert_eq!(model.focus(), None);
    let keys = [prefix(), key('m'), code(KeyCode::Left), key('d')];
    let (model, effects) = feed(model, keys);
    assert_eq!(arranges(&effects), vec![(Path::root(), None)]);
    assert_eq!(drawn(&model), vec![p("/a")]);
}

#[test]
fn a_pane_hidden_elsewhere_moves_focus() {
    let (model, _) = showing(&TWO);
    let hidden = hiding(&["/a", "/b"], "/a");
    let (model, effects) = feed(model, [arranged("/", Some(hidden))]);
    assert_eq!(model.focus(), Some(&p("/b")));
    assert!(effects.contains(&Effect::Detach(p("/a"))));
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

/// The process at `path`, running `sh -i`, now labelled `label`.
fn relabelled(path: &str, label: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        command: sh(),
        status: RUNNING,
        kind: Kind::Plain,
        folder: opened(),
    }))
}

/// Whether `effects` ask the mux anything, or attach or detach a pane.
fn touches_the_view(effects: &[Effect]) -> bool {
    effects.iter().any(|e| match e {
        Effect::Call(op) => matches!(
            op,
            Op::Open(_) | Op::Close(_) | Op::Arrange(..) | Op::Attach(_) | Op::WatchView
        ),
        Effect::Detach(_) => true,
        _ => false,
    })
}

/// A rename changes only what is shown: no mux call, no attach or detach,
/// and the view, tabs, arrangement and focus as they were, in a default tab,
/// where the pane may move, and in an arranged one, where it stays.
#[test]
fn a_rename_keeps_the_view() {
    let attached = |model: Model| {
        let size = sized(22, 39);
        feed(
            model,
            [screen("/a", size, b"$ "), screen("/b", size, b"$ ")],
        )
        .0
    };
    // A default tab: `a` renamed `zz` goes after `b`.
    let (model, _) = showing(&TWO);
    let model = attached(model);
    let (view, tabs) = (model.view().clone(), model.tabs().len());
    let (model, effects) = feed(model, [relabelled("/a", "zz")]);
    assert!(!touches_the_view(&effects), "{effects:?}");
    assert_eq!((model.view(), model.tabs().len()), (&view, tabs));
    assert_eq!(model.arrangement(&Path::root()), None);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(model.label_of(&p("/a")), "zz");
    assert_eq!(drawn(&model), vec![p("/b"), p("/a")], "a pane may move");
    for path in ["/a", "/b"] {
        let pane = model.pane(&p(path)).expect("still attached");
        assert!(pane.parser.screen().contents().contains('$'), "{path}");
    }
    // An arranged tab stays as arranged.
    let tiled = adopted(&["/a", "/b"]);
    let model = attached(showing_view(arranged("/", Some(tiled.clone())), &TWO));
    let (model, effects) = feed(model, [relabelled("/a", "zz")]);
    assert!(!touches_the_view(&effects), "{effects:?}");
    assert_eq!(model.arrangement(&Path::root()), Some(&tiled));
    assert_eq!(drawn(&model), vec![p("/a"), p("/b")]);
    // A project's rename keeps its tab.
    let model = in_project(&[("/g/a", RUNNING)]);
    let (model, effects) = feed(model, [project("/g", "renamed")]);
    assert!(!touches_the_view(&effects), "{effects:?}");
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.label_of(&p("/g")), "renamed");
}

/// `l` asks for a new label of the process in focus, or of the panel's row,
/// starting from the label it has; the same label asks nothing.
#[test]
fn a_rename_starts_from_its_label() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(model, [prefix(), key('l')]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Rename(p("/a")), "a".into())
    );
    let (model, effects) = feed(model, [key('x'), code(KeyCode::Enter)]);
    let label = Label::parse("ax").expect("a label");
    assert_eq!(
        calls(&effects),
        vec![Op::Rename {
            path: p("/a"),
            label
        }]
    );
    let (model, effects) = feed(model, [prefix(), key('l'), code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![], "the same label asks nothing");
    assert_eq!(model.mode(), &Mode::Work);
    // A project, from its row in the panel, where the panel starts on the
    // project's tab shown.
    let model = in_project(&[("/a", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('p'), key('l')]);
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::Rename(p("/g")), "godel".into())
    );
}

/// A project's tab draws its board, the plain processes directly in it; a
/// session in it has its own tab.
#[test]
fn a_project_tab_draws_its_board() {
    let mut inputs = vec![viewed(&["/g", "/g/s"]), project("/g", "godel")];
    inputs.extend([session("/g/s"), changed("/g/s/x", RUNNING)]);
    inputs.extend(tree(&[
        ("/g/b2", RUNNING),
        ("/g/b1", RUNNING),
        ("/top", RUNNING),
    ]));
    let wide = TermSize {
        rows: 24,
        cols: 120,
    };
    let model = start("main", false, wide, opened())
        .expect("a view starts")
        .0;
    let (model, _) = feed(model, inputs);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(drawn(&model), vec![p("/g/b1"), p("/g/b2")]);
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/g/s")));
    assert_eq!(drawn(&model), vec![p("/g/s"), p("/g/s/x")]);
}

/// The panel lists `/` and its plain processes, then each project by label
/// with what is in it by label, then, apart, what an older build kept.
#[test]
fn the_panel_lists_projects_with_their_sessions_by_label() {
    // Ids that sort against the labels, so the order seen is the labels'.
    let inputs = [
        viewed(&["/"]),
        project("/p2", "alpha"),
        project("/p1", "Beta"),
        named_session("/p1/s2", "api"),
        changed("/p1/s2/x", RUNNING),
        named_session("/p1/s1", "web"),
        named_session("/p1/s3", "Docs"),
        relabelled("/p1/b", "board"),
        named_session("/old", "older one"),
        relabelled("/t2", "a top"),
        relabelled("/t1", "b top"),
        relabelled("/z9/x", "orphan"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    let rows: Vec<String> = model.rows().iter().map(ToString::to_string).collect();
    let expected = [
        "/", "/t2", "/t1", "/p2", "/p1", "/p1/s2", "/p1/s2/x", "/p1/b", "/p1/s3", "/p1/s1", "/old",
        "/z9/x",
    ];
    assert_eq!(rows, expected);
    assert!(model.is_older(&p("/old")));
    assert!(
        model.is_older(&p("/z9/x")),
        "with no parent in the tree, apart too"
    );
    assert!(!model.is_older(&p("/t1")) && !model.is_older(&p("/p1")));
}

/// A session at `path`, labelled `label`.
fn named_session(path: &str, label: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        command: Command::new("claude"),
        status: RUNNING,
        kind: Kind::Session,
        folder: opened(),
    }))
}

/// The panel's selection stays on its row when a rename moves the row.
#[test]
fn the_panel_selection_stays_on_its_row() {
    let (model, _) = showing(&TWO);
    let (model, _) = feed(
        model,
        [prefix(), key('p'), code(KeyCode::Down), code(KeyCode::Down)],
    );
    assert_eq!(model.rows()[model.panel().selected], p("/b"));
    let (model, _) = feed(model, [relabelled("/b", "0 first")]);
    assert_eq!(model.rows(), vec![Path::root(), p("/b"), p("/a")]);
    assert_eq!(model.rows()[model.panel().selected], p("/b"));
}

/// Enter on a project's row opens its tab, and `e` on it ends it and all in
/// it once confirmed.
#[test]
fn the_panel_opens_and_ends_a_project() {
    let inputs = [
        viewed(&["/"]),
        project("/g", "godel"),
        changed("/g/b", RUNNING),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    assert_eq!(model.rows(), vec![Path::root(), p("/g"), p("/g/b")]);
    let (model, effects) = feed(
        model,
        [
            prefix(),
            key('p'),
            code(KeyCode::Down),
            code(KeyCode::Enter),
        ],
    );
    assert_eq!(calls(&effects), vec![Op::Open(p("/g"))]);
    let (model, _) = feed(model, [prefix(), key('p'), code(KeyCode::Down), key('e')]);
    assert_eq!(model.mode(), &Mode::Confirm(vec![p("/g"), p("/g/b")]));
    let (_, effects) = feed(model, [key('y')]);
    assert_eq!(calls(&effects), vec![Op::End(p("/g"))]);
}

/// A label is checked at the prompt as workspaces checks it, so one with an
/// unseen character, such as a zero-width space, makes nothing and says why.
#[test]
fn a_label_with_an_unseen_character_is_refused_at_the_prompt() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('w'), key('a')];
    inputs.extend([Input::Paste("\u{200b}".into()), code(KeyCode::Enter)]);
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    let error = model.error().expect("a message at the foot");
    assert!(error.contains("unseen"), "{error}");
}
