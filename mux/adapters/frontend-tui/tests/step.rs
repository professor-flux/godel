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

/// What a session of `agent` runs.
fn bridge(agent: &str) -> Command {
    Command::new("godel").arg("bridge").arg(agent)
}

/// The command of the start among `effects`.
fn started(effects: &[Effect]) -> Command {
    calls(effects)
        .into_iter()
        .find_map(|op| match op {
            Op::Start { command, .. } => Some(command),
            _ => None,
        })
        .expect("a start")
}

/// The agent the form offers, its folder `/repo`.
fn offered(model: &Model) -> &'static str {
    let form = model.form().expect("a form");
    assert_eq!(form.folder, "/repo");
    form.agent.name()
}

/// The keys of the form of a new project in the view's own folder that name
/// it `label`, and leave it open at its name.
fn project_named(label: &str) -> Vec<Input> {
    let mut inputs = vec![prefix(), key('w'), code(KeyCode::Tab)];
    inputs.extend((0..32).map(|_| code(KeyCode::Backspace)));
    inputs.extend(label.chars().map(key));
    inputs
}

/// The keys of the form of a new session that name it `label`, and leave
/// it open at its name.
fn session_named(label: &str) -> Vec<Input> {
    let mut inputs = vec![prefix(), key('a'), code(KeyCode::Tab), code(KeyCode::Tab)];
    inputs.extend((0..32).map(|_| code(KeyCode::Backspace)));
    inputs.extend(label.chars().map(key));
    inputs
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
        "screen",
    ] {
        assert!(start(part, false, TERM, opened()).is_err(), "{part}");
    }
    assert!(start("a/b", false, TERM, opened()).is_err());
    assert!(start("", false, TERM, opened()).is_err());
    let (_, effects) = start("main", false, TERM, opened()).unwrap();
    assert_eq!(
        effects,
        vec![
            Effect::Call(Op::WatchView),
            Effect::Call(Op::WatchTree),
            Effect::Call(Op::WatchStatus),
            Effect::Call(Op::WatchInbox)
        ]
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
    let inputs = [
        viewed(&["/x", "/y"]),
        project("/x", "x"),
        project("/y", "y"),
    ];
    let (model, _) = feed(
        begun(),
        inputs.into_iter().chain(tree(&[
            ("/x/a", RUNNING),
            ("/x/b", RUNNING),
            ("/x/c", RUNNING),
            ("/y/d", RUNNING),
        ])),
    );
    let (model, _) = feed(model, [prefix(), key('f'), prefix(), key('n')]);
    assert_eq!(model.focus(), Some(&p("/x/b")));
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/y")));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/x/b")))]);
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/x")));
    assert_eq!(model.focus(), Some(&p("/x/c")));
    let (_, effects) = feed(model, [key('k')]);
    assert_eq!(sends(&effects), vec![(p("/x/c"), b"k".to_vec())]);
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
        Just(Op::WatchStatus),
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
        Just(Held::Status),
    ];
    // What the hub sends: a session's status, or `Live`.
    let state = prop::sample::select(vec![
        "idle", "working", "waiting", "done", "failed", "ended",
    ]);
    let heard = prop_oneof![
        (path.clone(), state).prop_map(|(owner, state)| hub::Event::Published {
            topic: wire::Topic::new(owner, wire::Name::parse("status").expect("a name")),
            entry: hub::Entry {
                seq: hub::Seq(1),
                time: hub::Time(0),
                version: hub::Version(std::num::NonZeroU64::MIN),
                value: serde_json::json!({ "state": state }),
            },
        }),
        Just(hub::Event::Live(hub::Seq(1))),
    ];
    let button = prop::sample::select(vec![
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
    ]);
    // Anywhere, for what is not a press; a press only where it is no user's
    // move of focus: the foot's first item, the panel's edge and its rows
    // below the tree, above where the key guide lies after the prefix.
    let anywhere = (0..TERM.cols, 0..TERM.rows);
    let guide = TERM.rows - 10;
    let no_move = prop_oneof![
        Just((1, TERM.rows - 1)),
        (1..guide).prop_map(|row| (23, row)),
        (0u16..23, 12..guide),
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
        heard.prop_map(Input::Heard),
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
/// A frontend showing `/`, with a project at each of `paths`.
fn with_projects(paths: &[&str]) -> Model {
    let mut inputs = vec![viewed(&["/"])];
    inputs.extend(paths.iter().map(|path| project(path, &path[1..])));
    inputs.push(Input::Watched(Event::Live));
    feed(begun(), inputs).0
}

#[test]
fn an_open_answer_keeps_a_newer_view() {
    let (model, _) = choose(with_projects(&["/y", "/z"]), "/y");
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
    let (model, _) = choose(with_projects(&["/y"]), "/y");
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
    let inputs = [viewed(&["/"]), session("/api"), Input::Watched(Event::Live)];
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
    assert_eq!(model.shown(), Some(&Path::root()));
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

/// Chooses the panel row of `row`, by Enter, from the row the panel opens on.
fn choose(model: Model, row: &str) -> (Model, Vec<Effect>) {
    let (model, mut effects) = feed(model, [prefix(), key('p')]);
    let rows = model.rows();
    let at = rows.iter().position(|r| *r == p(row)).expect("a row");
    let from = model.panel().selected;
    let downs = (at + rows.len() - from) % rows.len();
    let mut inputs = vec![code(KeyCode::Down); downs];
    inputs.push(code(KeyCode::Enter));
    let (model, more) = feed(model, inputs);
    effects.extend(more);
    (model, effects)
}

/// Project `/p`, labelled `proj`, with sessions `/p/s2` labelled `api` and
/// `/p/s1` labelled `web`, so ids and labels disagree, each with a plain
/// process, and a plain `/p/x`; `/` holds a plain `/g` and an old-level
/// session `/o` with its own. The view holds `/` and `/p`.
fn seated_tree() -> Vec<Input> {
    vec![
        viewed(&["/", "/p"]),
        project("/p", "proj"),
        named_session("/p/s2", "api"),
        changed("/p/s2/t", RUNNING),
        named_session("/p/s1", "web"),
        changed("/p/s1/u", RUNNING),
        changed("/p/x", RUNNING),
        changed("/g", RUNNING),
        session("/o"),
        changed("/o/y", RUNNING),
        Input::Watched(Event::Live),
    ]
}

fn wide() -> Model {
    let size = TermSize {
        rows: 24,
        cols: 120,
    };
    start("main", false, size, opened())
        .expect("a view starts")
        .0
}

fn sorted(mut paths: Vec<Path>) -> Vec<Path> {
    paths.sort();
    paths
}

/// A tab draws its plain processes and its seat with the seat's own, and no
/// other session.
#[test]
fn a_tab_draws_its_own() {
    let (model, _) = feed(wide(), seated_tree());
    assert_eq!(model.shown(), Some(&Path::root()));
    assert_eq!(sorted(drawn(&model)), vec![p("/g"), p("/o"), p("/o/y")]);
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/p")));
    assert_eq!(
        sorted(drawn(&model)),
        vec![p("/p/s2"), p("/p/s2/t"), p("/p/x")]
    );
}

/// The seat leads: it takes the left two thirds, and the tab's own plain
/// processes come before the seat's own in the right third.
#[test]
fn a_project_tab_draws_its_board_and_its_seat() {
    let (model, _) = feed(wide(), seated_tree());
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(drawn(&model), vec![p("/p/s2"), p("/p/x"), p("/p/s2/t")]);
    let lead = model.layout().expect("a layout").drawn[0].1;
    assert_eq!((lead.col, lead.cols.get()), (24, 63));
}

/// With none chosen, a tab seats its first session by label; a chosen one
/// stays seated.
#[test]
fn a_tab_seats_its_first_session_until_one_is_chosen() {
    let (model, _) = feed(wide(), seated_tree());
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s2")));
    assert_eq!(model.seat_of(&Path::root()), Some(p("/o")));
    let (model, _) = choose(model, "/p/s1");
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    let (model, _) = feed(model, [changed("/p/x", RUNNING)]);
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
}

/// A seated session's end seats the next by label, and focus stays on a drawn
/// process.
#[test]
fn the_seat_falls_to_the_next_session_when_it_ends() {
    let (model, _) = feed(wide(), seated_tree());
    let (model, _) = choose(model, "/p/s1");
    assert_eq!(model.focus(), Some(&p("/p/s1")));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/p/s1")))]);
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s2")));
    let focus = model.focus().expect("a focus").clone();
    assert!(drawn(&model).contains(&focus), "{focus}");
}

/// Every row shows its home tab, and leaves the panel.
#[test]
fn every_row_shows_the_tab_that_holds_it() {
    for (row, home) in [
        ("/p", "/p"),
        ("/g", "/"),
        ("/p/s1", "/p"),
        ("/o/y", "/"),
        ("/p/x", "/p"),
        ("/", "/"),
        ("/p/s2/t", "/p"),
        ("/o", "/"),
    ] {
        let (model, _) = feed(wide(), seated_tree());
        let (next, _) = choose(model, row);
        assert_eq!(next.shown(), Some(&p(home)), "{row}");
        assert_eq!(next.mode(), &Mode::Work, "{row}");
    }
}

/// A row whose home tab is not in the view opens it, and shows it once a
/// view holds it.
#[test]
fn a_row_opens_its_home_tab() {
    let mut inputs = seated_tree();
    inputs[0] = viewed(&["/"]);
    let (model, _) = feed(wide(), inputs);
    let (model, effects) = choose(model, "/p/s1/u");
    assert_eq!(calls(&effects), vec![Op::Open(p("/p"))]);
    let (model, _) = feed(model, [viewed(&["/", "/p"])]);
    assert_eq!(model.shown(), Some(&p("/p")));
    assert_eq!(model.focus(), Some(&p("/p/s1/u")));
}

/// A session's row seats it and focuses it.
#[test]
fn a_session_row_seats_it_and_focuses_it() {
    let (model, _) = feed(wide(), seated_tree());
    let (model, effects) = choose(model, "/p/s1");
    let asked = calls(&effects);
    let of_the_mux = |op: &Op| matches!(op, Op::Open(_) | Op::Close(_) | Op::Arrange(..));
    assert!(!asked.iter().any(of_the_mux), "{asked:?}");
    assert_eq!(model.shown(), Some(&p("/p")));
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    assert_eq!(model.focus(), Some(&p("/p/s1")));
    assert!(!drawn(&model).contains(&p("/p/s2")));
}

/// A process's row seats the session it is in and focuses the process.
#[test]
fn a_process_row_seats_its_session_and_focuses_it() {
    let (model, _) = feed(wide(), seated_tree());
    let (model, _) = choose(model, "/p/s1/u");
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    assert_eq!(model.focus(), Some(&p("/p/s1/u")));
    let (model, _) = choose(model, "/p/x");
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    assert_eq!(model.focus(), Some(&p("/p/x")));
}

/// In an arranged tab, a seat takes the place of the session the arrangement
/// holds, and that session is not drawn.
#[test]
fn a_seat_takes_the_arranged_place_of_the_last() {
    let w = Weight::MIN;
    let stored = Arrangement {
        tiled: Some(Split::Across(vec![
            (w, Split::Pane(p("/p/s2"))),
            (w, Split::Pane(p("/p/x"))),
        ])),
        ..Arrangement::default()
    };
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/s1");
    let layout = model.layout().expect("a layout");
    let at = |q: &str| {
        layout
            .drawn
            .iter()
            .find(|(r, _)| *r == p(q))
            .map(|(_, a)| a.col)
    };
    // The seat's own, `/p/s1/u`, is tiled at the end.
    assert_eq!(at("/p/s1"), Some(24));
    assert_eq!(at("/p/x"), Some(24 + 32));
    assert_eq!(at("/p/s1/u"), Some(24 + 64));
    assert_eq!(at("/p/s2"), None);
}

#[test]
fn a_session_starts_in_its_project_with_its_folder_and_is_seated() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let (model, effects) = feed(model, session_named("api"));
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("a form");
    assert_eq!((form.name.as_str(), form.folder.as_str()), ("api", "/repo"));
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started(&effects), bridge("claude"));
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
    let Op::Start { size: asked, .. } = &start else {
        unreachable!()
    };
    let asked = *asked;
    let (model, effects) = feed(model, [Input::Answer(start, drew("/g/k3", Kind::Session))]);
    assert_eq!(model.pending(), Some(&p("/g/k3")));
    let of_the_mux = |op: &Op| matches!(op, Op::Open(_) | Op::Close(_) | Op::Arrange(..));
    assert!(!calls(&effects).iter().any(of_the_mux));
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.seat_of(&p("/g")), Some(p("/g/k3")));
    let (model, _) = feed(model, [session("/g/k3")]);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.pending(), None);
    assert_eq!(model.focus(), Some(&p("/g/k3")));
    assert_eq!(asked, Some(area_of(&model, &p("/g/k3"))), "the seat's area");
}

/// The form opens at its agent: the right arrow moves to the next agent
/// and from the last to the first, a key that names none or a paste changes
/// nothing, and Enter starts the session as `godel bridge <agent>`.
#[test]
fn a_session_runs_the_agent_chosen() {
    let inputs = [prefix(), key('a')];
    let (model, effects) = feed(in_project(&[("/g/a", RUNNING)]), inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(offered(&model), "claude");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "pi");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "opencode");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "agy");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "claude");
    let typed = [
        code(KeyCode::Right),
        key('x'),
        code(KeyCode::Backspace),
        Input::Paste("claude".into()),
    ];
    let (model, effects) = feed(model, typed);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(offered(&model), "pi");
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started(&effects), bridge("pi"));
    assert_eq!(model.mode(), &Mode::Work);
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
    let (model, effects) = feed(model, project_named("godel"));
    assert_eq!(calls(&effects), vec![]);
    let label = Label::parse("godel").expect("a label");
    let form = model.form().expect("a form");
    assert_eq!((form.name.as_str(), form.folder.as_str()), ("godel", ""));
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
    let mut inputs = session_named(" ");
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let error = model.form().and_then(|f| f.error.as_deref());
    assert!(error.is_some_and(|e| e.contains("not a name")), "{error:?}");
}

#[test]
fn a_refused_session_leaves_no_tab_and_no_pending() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let (model, _) = feed(model, [prefix(), key('a'), code(KeyCode::Enter)]);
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
        project("/api", "api"),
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
    let (model, effects) = feed(model, [project("/api", "api")]);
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
        viewed(&["/", "/g"]),
        project("/g", "godel"),
        session("/g/api"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    let unknown = Input::Answer(Op::Attach(p("/g/api")), Reply::Refused("Unknown".into()));
    let (_, effects) = feed(model, [unknown]);
    assert_eq!(closes(&effects), 0);
}

#[test]
fn a_failed_close_is_not_made_again_at_once() {
    let inputs = [
        viewed(&["/", "/api"]),
        project("/api", "api"),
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
fn a_pending_project_keeps_its_tab() {
    let model = in_project(&[("/g/a", RUNNING)]);
    let mut inputs = project_named("n");
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    let make = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Make { .. }))
        .expect("a make");
    let made = serde_json::json!({"path": "/n", "label": "n", "folder": "/work"});
    let (model, _) = feed(model, [Input::Answer(make, Reply::Value(made))]);
    let tabs = serde_json::json!({ "tabs": [{"path": "/"}, {"path": "/g"}, {"path": "/n"}] });
    let answer = Input::Answer(Op::Open(p("/n")), Reply::Value(tabs));
    let (model, _) = feed(model, [answer, viewed(&["/", "/g", "/n"])]);
    assert_eq!(model.pending(), Some(&p("/n")));
    assert_eq!(model.tabs().len(), 3);
    assert_eq!(model.shown(), Some(&p("/n")));
    let (model, _) = feed(model, [project("/n", "n")]);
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
    let (model, _) = feed(wide(), inputs);
    // Enter on a process focuses it and leaves, asking the mux nothing.
    let inputs = [
        prefix(),
        key('p'),
        code(KeyCode::Down),
        code(KeyCode::Down),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.focus(), Some(&p("/api/tests")));
    // `e` asks how much goes.
    let (model, _) = feed(model, [prefix(), key('p'), code(KeyCode::Down), key('e')]);
    assert_eq!(
        model.mode(),
        &Mode::Confirm(vec![p("/api"), p("/api/tests")])
    );
    let (model, effects) = feed(model, [key('n'), prefix(), key('p'), code(KeyCode::Down)]);
    assert_eq!(calls(&effects), vec![]);
    // Enter on a session whose home tab, `/`, the view holds seats it and leaves.
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.focus(), Some(&p("/api")));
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
    adopt(&Path::root(), None, &named(&procs))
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
    assert_eq!(model.focus(), Some(&p("/b")));
    assert_eq!(model.mode(), &Mode::Work);
}

/// A hidden seat comes back from its row, from another tab too: its row
/// shows its project's tab and tiles it again there.
#[test]
fn a_hidden_session_comes_back_from_its_row() {
    let live = [p("/g/api"), p("/g/x")];
    let arrangement = hide(&adopt(&p("/g"), None, &named(&live)), &p("/g/api"));
    let inputs = vec![
        arranged("/g", Some(arrangement.clone())),
        project("/g", "godel"),
        session("/g/api"),
        changed("/g/x", RUNNING),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(begun(), inputs);
    assert_eq!(model.shown(), Some(&Path::root()));
    let (model, effects) = choose(model, "/g/api");
    assert!(!calls(&effects).contains(&Op::Open(p("/g"))));
    let back = beside(&arrangement, None, &p("/g/api"));
    assert_eq!(arranges(&effects), vec![(p("/g"), Some(back))]);
    assert_eq!(model.shown(), Some(&p("/g")));
    assert_eq!(model.focus(), Some(&p("/g/api")));
    assert_eq!(drawn(&model).len(), 2);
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
    let arrangement = adopt(&side, None, &named(&[p("/s/x"), p("/s/y")]));
    let change = Change::Arrange(side.clone(), Some(arrangement));
    let view = apply(&view, &root, &change).expect("arranges");
    let mut inputs = vec![Input::Viewed(view), project("/s", "s")];
    inputs.extend(tree(&[("/s/x", RUNNING), ("/s/y", RUNNING)]));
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

/// A view of this frontend's older value that comes after every answer is that
/// value's own view, late: the newer ask stands until its view comes, and a
/// view of another value after that stands.
#[test]
fn a_view_of_an_older_arrange_after_the_answers_keeps_the_newer() {
    let (model, _) = showing(&THREE);
    let (model, _) = feed(model, [prefix(), key('m')]);
    let (model, _) = feed(model, [code(KeyCode::Right), code(KeyCode::Right)]);
    let once = right(&adopted(&["/a", "/b", "/c"]), "/a");
    let twice = right(&once, "/a");
    let answers = [answered(&once, stored()), answered(&twice, stored())];
    let (model, _) = feed(model, answers);
    let (model, _) = feed(model, [arranged("/", Some(once))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    let (model, _) = feed(model, [arranged("/", Some(twice.clone()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&twice));
    let elsewhere = right(&twice, "/b");
    let (model, _) = feed(model, [arranged("/", Some(elsewhere.clone()))]);
    assert_eq!(model.arrangement(&Path::root()), Some(&elsewhere));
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
    let mut inputs = project_named("a");
    inputs.extend([Input::Paste("\u{200b}".into()), code(KeyCode::Enter)]);
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let error = model
        .form()
        .and_then(|f| f.error.clone())
        .expect("a reason in the form");
    assert!(error.contains("unseen"), "{error}");
}

/// The opens and closes in `effects`, in order.
fn tab_calls(effects: &[Effect]) -> Vec<Op> {
    calls(effects)
        .into_iter()
        .filter(|op| matches!(op, Op::Open(_) | Op::Close(_)))
        .collect()
}

/// A tab the tree shows as a session or process gives way to its home tab:
/// the home tab opens if the view lacks it, then the process's closes; the
/// one shown shows its home tab, with the session seated and in focus.
#[test]
fn a_session_tab_gives_way_to_its_projects() {
    let inputs = vec![
        viewed(&["/p/c", "/q/b", "/o", "/p/x"]),
        project("/p", "p"),
        project("/q", "q"),
        session("/p/a"),
        session("/p/c"),
        session("/q/b"),
        session("/o"),
        changed("/p/x", RUNNING),
        Input::Watched(Event::Live),
    ];
    let (model, effects) = feed(wide(), inputs);
    assert_eq!(
        tab_calls(&effects),
        vec![
            Op::Open(p("/p")),
            Op::Close(p("/p/c")),
            Op::Open(p("/q")),
            Op::Close(p("/q/b")),
            Op::Open(Path::root()),
            Op::Close(p("/o")),
            Op::Close(p("/p/x")),
        ]
    );
    // `/p/c` is not the first by label, so only giving way seats it.
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/c")));
    let (model, _) = feed(
        model,
        [viewed(&["/p/c", "/q/b", "/o", "/p/x", "/p", "/q", "/"])],
    );
    assert_eq!(model.shown(), Some(&p("/p")));
    assert_eq!(model.focus(), Some(&p("/p/c")));
    let (model, effects) = feed(model, [viewed(&["/p", "/q", "/"])]);
    assert_eq!(tab_calls(&effects), vec![]);
    assert_eq!(model.shown(), Some(&p("/p")));
}

/// Two frontends giving way at once: the second's close finds no tab, which
/// shows nothing, and no input after makes it again.
#[test]
fn a_second_frontends_give_way_is_harmless() {
    let inputs = || {
        vec![
            viewed(&["/", "/p", "/p/a"]),
            project("/p", "p"),
            session("/p/a"),
            Input::Watched(Event::Live),
        ]
    };
    let (first, effects) = feed(wide(), inputs());
    assert_eq!(tab_calls(&effects), vec![Op::Close(p("/p/a"))]);
    let (second, effects) = feed(wide(), inputs());
    assert_eq!(tab_calls(&effects), vec![Op::Close(p("/p/a"))]);
    let no_tab = Input::Answer(Op::Close(p("/p/a")), Reply::Refused("NoTab".into()));
    let (second, effects) = feed(second, [no_tab]);
    assert_eq!(second.error(), None);
    assert_eq!(tab_calls(&effects), vec![]);
    let (second, effects) = feed(second, [changed("/p/z", RUNNING), key('k')]);
    assert_eq!(tab_calls(&effects), vec![]);
    let (first, _) = feed(first, [viewed(&["/", "/p"])]);
    let (second, effects) = feed(second, [viewed(&["/", "/p"])]);
    assert_eq!(tab_calls(&effects), vec![]);
    for model in [first, second] {
        assert_eq!(model.view().paths(), [&Path::root(), &p("/p")]);
    }
}

/// A give-way close that fails is made again once a view comes, not before.
#[test]
fn a_failed_give_way_is_made_again_with_the_next_view() {
    let inputs = vec![
        viewed(&["/", "/p", "/p/a"]),
        project("/p", "p"),
        session("/p/a"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(wide(), inputs);
    let failed = Input::Answer(Op::Close(p("/p/a")), Reply::Failed("no mux".into()));
    let (model, effects) = feed(model, [failed, key('k')]);
    assert_eq!(tab_calls(&effects), vec![]);
    let (_, effects) = feed(model, [viewed(&["/", "/p", "/p/a"])]);
    assert_eq!(tab_calls(&effects), vec![Op::Close(p("/p/a"))]);
}

/// `Start` goes below the seat when the focus is the seat or below it, and
/// below the tab otherwise.
#[test]
fn a_start_goes_below_the_seat_in_focus() {
    let parent_of = |effects: &[Effect]| {
        calls(effects).into_iter().find_map(|op| match op {
            Op::Start { parent, .. } => Some(parent),
            _ => None,
        })
    };
    for (focus, parent) in [("/p/s1", "/p/s1"), ("/p/s1/u", "/p/s1"), ("/p/x", "/p")] {
        let (model, _) = choose(feed(wide(), seated_tree()).0, focus);
        assert_eq!(model.focus(), Some(&p(focus)));
        let (_, effects) = feed(model, starting('c'));
        assert_eq!(parent_of(&effects), Some(p(parent)), "{focus}");
    }
}

/// An open answers whoever made it, but moves only the frontend that asked:
/// one that was not showing the process's tab stays where it was, and the
/// one that was shows the home tab of the tab it showed, not another opened.
#[test]
fn a_give_way_moves_no_frontend_that_was_not_showing_it() {
    let tabs = |paths: &[&str]| {
        let tabs: Vec<_> = paths
            .iter()
            .map(|t| serde_json::json!({"path": t}))
            .collect();
        Reply::Value(serde_json::json!({ "tabs": tabs }))
    };
    let inputs = vec![
        viewed(&["/", "/p/a"]),
        project("/p", "p"),
        session("/p/a"),
        Input::Watched(Event::Live),
    ];
    let (model, effects) = feed(wide(), inputs);
    assert_eq!(
        tab_calls(&effects),
        vec![Op::Open(p("/p")), Op::Close(p("/p/a"))]
    );
    let answer = Input::Answer(Op::Open(p("/p")), tabs(&["/", "/p/a", "/p"]));
    let (model, _) = feed(model, [answer, viewed(&["/", "/p/a", "/p"])]);
    assert_eq!(model.shown(), Some(&Path::root()));

    let inputs = vec![
        viewed(&["/p/c", "/q/b"]),
        project("/p", "p"),
        project("/q", "q"),
        session("/p/c"),
        session("/q/b"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(wide(), inputs);
    let all = ["/p/c", "/q/b", "/p", "/q"];
    let (model, _) = feed(model, [viewed(&all)]);
    assert_eq!(model.shown(), Some(&p("/p")));
    let answers = [
        Input::Answer(Op::Open(p("/p")), tabs(&all)),
        Input::Answer(Op::Open(p("/q")), tabs(&all)),
    ];
    let (model, _) = feed(model, answers);
    assert_eq!(model.shown(), Some(&p("/p")));
}

/// The row chosen last is the tab shown, though a tab an earlier row opened
/// arrives after it.
#[test]
fn the_last_row_chosen_is_shown() {
    let mut inputs = seated_tree();
    inputs[0] = viewed(&["/"]);
    let (model, _) = feed(wide(), inputs);
    let (model, effects) = choose(model, "/p/s1/u");
    assert_eq!(tab_calls(&effects), vec![Op::Open(p("/p"))]);
    let (model, _) = choose(model, "/g");
    let view = serde_json::json!({ "tabs": [{"path": "/"}, {"path": "/p"}] });
    let answer = Input::Answer(Op::Open(p("/p")), Reply::Value(view));
    let (model, _) = feed(model, [viewed(&["/", "/p"]), answer]);
    assert_eq!(model.shown(), Some(&Path::root()));
}

/// `/p` arranged with `/p/s2`, the seat, at the left and `/p/x` at the
/// right, shown.
fn arranged_seat(stored: Arrangement) -> Model {
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    let (model, _) = feed(wide(), inputs);
    choose(model, "/p").0
}

fn seat_left() -> Arrangement {
    let w = Weight::MIN;
    Arrangement {
        tiled: Some(Split::Across(vec![
            (w, Split::Pane(p("/p/s2"))),
            (w, Split::Pane(p("/p/x"))),
        ])),
        ..Arrangement::default()
    }
}

fn col_of(model: &Model, path: &str) -> Option<u16> {
    let layout = model.layout().expect("a layout");
    layout
        .drawn
        .iter()
        .find(|(q, _)| *q == p(path))
        .map(|(_, a)| a.col)
}

/// Starts a session labelled `new` in the tab shown, answered at `/p/k3`,
/// which then arrives; gives the start's size and every effect after it.
fn new_session(model: Model) -> (Model, Option<Size>, Vec<Effect>) {
    let mut inputs = session_named("new");
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    let start = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Start { .. }))
        .expect("a start");
    let Op::Start { size, .. } = &start else {
        unreachable!()
    };
    let size = *size;
    let answer = Input::Answer(start, drew("/p/k3", Kind::Session));
    let (model, effects) = feed(model, [answer, named_session("/p/k3", "new")]);
    (model, size, effects)
}

/// A new session in an arranged tab takes the seat's place, at the size it
/// started at, and stores nothing.
#[test]
fn a_new_session_takes_the_arranged_place_of_the_last() {
    let model = arranged_seat(seat_left());
    let (model, size, effects) = new_session(model);
    assert_eq!(arranges(&effects), vec![]);
    assert_eq!(col_of(&model, "/p/k3"), Some(24));
    assert_eq!(size, Some(area_of(&model, &p("/p/k3"))));
    assert_eq!(col_of(&model, "/p/s2"), None);
}

/// A new session in the place of a hidden seat is drawn, tiled again.
#[test]
fn a_new_session_in_a_hidden_seats_place_is_drawn() {
    let model = arranged_seat(hide(&seat_left(), &p("/p/s2")));
    let (model, size, _) = new_session(model);
    assert!(col_of(&model, "/p/k3").is_some());
    assert_eq!(size, Some(area_of(&model, &p("/p/k3"))));
}

/// When the seat ends, the next takes its place in an arranged tab.
#[test]
fn a_seat_takes_the_place_of_an_ended_one() {
    let model = arranged_seat(seat_left());
    assert_eq!(col_of(&model, "/p/s2"), Some(24));
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/p/s2")))]);
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    assert_eq!(col_of(&model, "/p/s1"), Some(24));
}

/// A seat that falls to the next session does not take a hidden place: a
/// hidden seat that ends leaves the next drawn.
#[test]
fn a_seat_takes_no_hidden_place() {
    let stored = Arrangement {
        tiled: Some(Split::Pane(p("/p/x"))),
        hidden: vec![p("/p/s2")],
        ..Arrangement::default()
    };
    let model = arranged_seat(stored);
    assert_eq!(col_of(&model, "/p/s2"), None);
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/p/s2")))]);
    assert_eq!(model.seat_of(&p("/p")), Some(p("/p/s1")));
    assert!(col_of(&model, "/p/s1").is_some());
}

/// An ended plain process lends no place to a seat; the session's place goes
/// to the seat.
#[test]
fn an_ended_plain_lends_no_place() {
    let w = Weight::MIN;
    let stored = Arrangement {
        tiled: Some(Split::Across(vec![
            (w, Split::Pane(p("/p/a"))),
            (w, Split::Pane(p("/p/x"))),
            (w, Split::Pane(p("/p/s2"))),
        ])),
        ..Arrangement::default()
    };
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    inputs.insert(1, changed("/p/a", RUNNING));
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p");
    let (model, _) = feed(model, [Input::Watched(Event::Ended(p("/p/a")))]);
    let (model, _) = choose(model, "/p/s1");
    assert_eq!(col_of(&model, "/p/x"), Some(24));
    assert_eq!(col_of(&model, "/p/s1"), Some(24 + 32));
}

/// A new session in an arranged tab with no seat's place starts at the size
/// it is drawn at.
#[test]
fn a_new_session_starts_where_it_is_drawn() {
    let w = Weight::MIN;
    let stored = Arrangement {
        tiled: Some(Split::Down(vec![
            (w, Split::Pane(p("/p/y"))),
            (w, Split::Pane(p("/p/x"))),
        ])),
        ..Arrangement::default()
    };
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    inputs.retain(|i| !matches!(i, Input::Watched(Event::Changed(p)) if p.kind == Kind::Session));
    inputs.insert(1, changed("/p/y", RUNNING));
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/x");
    let (model, size, _) = new_session(model);
    assert_eq!(size, Some(area_of(&model, &p("/p/k3"))));
}

/// A tab the user moves to after choosing a row whose tab is opening stays
/// shown, and so does the tab shown when that open fails.
#[test]
fn a_tab_shown_after_a_row_stays_shown() {
    let mut inputs = seated_tree();
    inputs[0] = viewed(&["/", "/q"]);
    inputs.insert(1, project("/q", "q"));
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/s1/u");
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&p("/q")));
    let (model, _) = feed(model, [viewed(&["/", "/q", "/p"])]);
    assert_eq!(model.shown(), Some(&p("/q")));

    let mut inputs = seated_tree();
    inputs[0] = viewed(&["/"]);
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/s1/u");
    let failed = Input::Answer(Op::Open(p("/p")), Reply::Failed("no mux".into()));
    let (model, _) = feed(model, [failed, viewed(&["/", "/p"])]);
    assert_eq!(model.shown(), Some(&Path::root()));
}

/// A new session starts at the size it is drawn at though the arrangement
/// holds a path that is gone, and while the tab has a seat.
#[test]
fn a_new_session_starts_where_it_is_drawn_past_a_gone_path() {
    let stored = Arrangement {
        tiled: Some(Split::Across(vec![
            (Weight::new(3).expect("a weight"), Split::Pane(p("/p/x"))),
            (Weight::MIN, Split::Pane(p("/p/gone"))),
        ])),
        ..Arrangement::default()
    };
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/x");
    let (model, size, _) = new_session(model);
    assert_eq!(size, Some(area_of(&model, &p("/p/k3"))));
}

/// A failed open of `/` with nothing to show is made again with the next
/// view, not on every answer.
#[test]
fn a_failed_root_open_is_made_again_with_the_next_view() {
    let inputs = [viewed(&["/zz"]), Input::Watched(Event::Live)];
    let (model, effects) = feed(begun(), inputs);
    assert_eq!(calls(&effects), vec![Op::Open(Path::root())]);
    let failed = Input::Answer(Op::Open(Path::root()), Reply::Failed("no mux".into()));
    let (model, effects) = feed(model, [failed, Input::Resized(TERM)]);
    assert_eq!(tab_calls(&effects), vec![]);
    let (_, effects) = feed(model, [viewed(&["/zz"])]);
    assert_eq!(tab_calls(&effects), vec![Op::Open(Path::root())]);
}

/// Showing the tab already shown leaves an open waiting to show its tab.
#[test]
fn the_tab_shown_again_keeps_an_open_waiting() {
    let mut inputs = seated_tree();
    inputs[0] = viewed(&["/"]);
    let (model, _) = feed(wide(), inputs);
    let (model, _) = choose(model, "/p/s1/u");
    let (model, _) = feed(model, [prefix(), key('t')]);
    assert_eq!(model.shown(), Some(&Path::root()));
    let (model, _) = feed(model, [viewed(&["/", "/p"])]);
    assert_eq!(model.shown(), Some(&p("/p")));
}

/// A new session in a tab with no seat, whose arrangement holds an ended
/// session, takes that place and starts at the size it is drawn at.
#[test]
fn a_new_session_in_a_tab_with_no_seat_starts_where_it_is_drawn() {
    let stored = Arrangement {
        tiled: Some(Split::Across(vec![
            (Weight::new(3).expect("a weight"), Split::Pane(p("/p/x"))),
            (Weight::MIN, Split::Pane(p("/p/s2"))),
        ])),
        ..Arrangement::default()
    };
    let mut inputs = seated_tree();
    inputs[0] = arranged("/p", Some(stored));
    let (model, _) = feed(wide(), inputs);
    let ended = [p("/p/s1"), p("/p/s2")].map(|s| Input::Watched(Event::Ended(s)));
    let (model, _) = feed(model, ended);
    let (model, _) = choose(model, "/p/x");
    assert_eq!(model.seat_of(&p("/p")), None);
    let (model, size, _) = new_session(model);
    assert_eq!(size, Some(area_of(&model, &p("/p/k3"))));
}

/// A give-way to a home tab the view holds cancels a show still waiting, as
/// any tab shown does.
#[test]
fn a_give_way_cancels_a_waiting_show() {
    let (model, _) = feed(wide(), [viewed(&["/p/a", "/p"])]);
    assert_eq!(model.shown(), Some(&p("/p/a")));
    let mut inputs = project_named("n");
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    let make = calls(&effects)
        .into_iter()
        .find(|op| matches!(op, Op::Make { .. }))
        .expect("a make");
    let made = serde_json::json!({"path": "/n", "label": "n", "folder": "/work"});
    let (model, _) = feed(model, [Input::Answer(make, Reply::Value(made))]);
    let tree = [
        project("/p", "p"),
        session("/p/a"),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(model, tree);
    assert_eq!(model.shown(), Some(&p("/p")));
    let (model, _) = feed(model, [viewed(&["/p/a", "/p", "/n"])]);
    assert_eq!(model.shown(), Some(&p("/p")));
}

// The inbox screen.

/// The time the inbox tests run at, in milliseconds since the epoch.
const NOW: u64 = 1_800_000_000_000;
const MINUTE: u64 = 60_000;

fn item_id(text: &str) -> inbox::ItemId {
    inbox::ItemId::parse(text).expect("an item id")
}

fn item(source: inbox::Source, text: &str, links: &[&str], ago: u64) -> inbox::Item {
    inbox::Item {
        source,
        text: text.into(),
        links: links.iter().map(|l| l.to_string()).collect(),
        received: NOW - ago,
    }
}

/// What the inbox's subscription heard of `topic` holding `value`.
fn inboxed(topic: wire::Topic, value: serde_json::Value) -> Input {
    Input::Inbox(hub::Event::Published {
        topic,
        entry: hub::Entry {
            seq: hub::Seq(1),
            time: hub::Time(0),
            version: hub::Version(std::num::NonZeroU64::MIN),
            value,
        },
    })
}

fn intake(id: &str, state: &inbox::Intake) -> Input {
    let topic = inbox::intake_topic(&p("/inbox"), &item_id(id));
    inboxed(topic, serde_json::to_value(state).expect("json"))
}

fn reel() -> inbox::Item {
    item(
        inbox::Source::Telegram,
        "I like this type of transition",
        &["https://instagram.com/reel/Cx1"],
        2 * MINUTE,
    )
}

/// The three items of the design's mockup, newest first: a reel, a note and
/// a terminal's idea.
fn three_items() -> Vec<Input> {
    use inbox::{Intake, Source};
    vec![
        intake("tg-1-901", &Intake::Unsorted(reel())),
        intake(
            "tg-1-902",
            &Intake::Unsorted(item(
                Source::Telegram,
                "remember: ask Riya about the referral",
                &[],
                60 * MINUTE,
            )),
        ),
        intake(
            "t-0000000000000001",
            &Intake::Unsorted(item(
                Source::Terminal,
                "idea: thread on rust error handling",
                &[],
                180 * MINUTE,
            )),
        ),
    ]
}

/// The intake, `/inbox`, labelled `inbox`, directly under `/`.
fn the_intake(status: Status) -> Input {
    changed("/inbox", status)
}

/// A frontend showing `/`, with three projects, the intake in `status`, and
/// `items` in the inbox.
fn with_inbox(status: Status, items: Vec<Input>) -> Model {
    let mut inputs = vec![
        viewed(&["/"]),
        project("/j", "job-search"),
        project("/c", "content-creation"),
        project("/g", "godel"),
        the_intake(status),
        Input::Watched(Event::Live),
    ];
    inputs.extend(items);
    inputs.push(Input::Inbox(hub::Event::Live(hub::Seq(1))));
    feed(begun(), inputs).0
}

/// The inbox screen open on `items`, the time learnt.
fn in_inbox(items: Vec<Input>) -> Model {
    let model = with_inbox(RUNNING, items);
    feed(model, [prefix(), key('i'), Input::Tick(NOW)]).0
}

/// The hub topics the model holds, as the inbox core reads them.
fn held(items: Vec<Input>) -> inbox::Held {
    let topics = items
        .into_iter()
        .map(|input| match input {
            Input::Inbox(hub::Event::Published { topic, entry }) => (topic, entry.value),
            other => panic!("{other:?}"),
        })
        .collect();
    inbox::Held(topics)
}

fn publishes(effects: &[Effect]) -> Vec<Op> {
    calls(effects)
        .into_iter()
        .filter(|op| matches!(op, Op::Publish { .. }))
        .collect()
}

/// The publish of the first of `out`, with the rest to follow.
fn publish_of(mut out: Vec<(wire::Topic, serde_json::Value)>) -> Op {
    let (topic, value) = out.remove(0);
    Op::Publish {
        topic,
        value,
        then: out,
    }
}

fn ok() -> Reply {
    Reply::Value(serde_json::json!({}))
}

#[test]
fn i_opens_the_inbox() {
    let model = with_inbox(RUNNING, three_items());
    let (model, effects) = feed(model, [prefix(), key('i')]);
    assert_eq!(*model.mode(), Mode::Inbox { selected: 0 });
    // The ages shown need the time, which comes as a tick.
    assert!(effects.contains(&Effect::Wake(0)), "{effects:?}");
    let (_, effects) = start("main", false, TERM, opened()).expect("starts");
    assert!(
        effects.contains(&Effect::Call(Op::WatchInbox)),
        "{effects:?}"
    );
}

#[test]
fn a_number_sends_in_order() {
    let model = in_inbox(three_items());
    let id = item_id("tg-1-901");
    let out = inbox::send(&held(three_items()), &id, &p("/c"), NOW).expect("a send");
    assert_eq!(out.len(), 3, "Sending, New, then Sent");
    // Projects are numbered in the panel's order: by label.
    let (model, effects) = step(model, key('1'));
    let first = publish_of(out.clone());
    assert_eq!(publishes(&effects), vec![first.clone()]);
    let (model, effects) = step(model, Input::Answer(first, ok()));
    let second = publish_of(out[1..].to_vec());
    assert_eq!(publishes(&effects), vec![second.clone()]);
    let (model, effects) = step(model, Input::Answer(second, ok()));
    let third = publish_of(out[2..].to_vec());
    assert_eq!(publishes(&effects), vec![third.clone()]);
    let (model, effects) = step(model, Input::Answer(third, ok()));
    assert!(publishes(&effects).is_empty());
    assert_eq!(model.note(), Some("sent to content-creation"));
    assert!(matches!(model.mode(), Mode::Inbox { .. }));
}

#[test]
fn a_failed_publish_stops_the_send_and_says_why() {
    let model = in_inbox(three_items());
    let (model, effects) = step(model, key('1'));
    let first = publishes(&effects).remove(0);
    let (model, effects) = step(model, Input::Answer(first, Reply::Failed("down".into())));
    assert!(publishes(&effects).is_empty(), "{effects:?}");
    let error = model.error().expect("an error");
    assert!(error.contains("down"), "{error}");
    let (_, effects) = step(
        in_inbox(three_items()),
        Input::Answer(
            publishes(&step(in_inbox(three_items()), key('1')).1).remove(0),
            Reply::Refused("OutOfReach".into()),
        ),
    );
    assert!(publishes(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_sending_row_only_finishes_to_its_project() {
    let sending = vec![intake(
        "tg-1-901",
        &inbox::Intake::Sending {
            item: reel(),
            to: p("/c"),
        },
    )];
    let model = in_inbox(sending.clone());
    let (model, effects) = step(model, key('2'));
    assert!(publishes(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        model.error(),
        Some("finish sending to content-creation first")
    );
    let (_, effects) = step(model, code(KeyCode::Enter));
    let out = inbox::send(&held(sending), &item_id("tg-1-901"), &p("/c"), NOW).expect("a send");
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
}

#[test]
fn d_dismisses() {
    let model = in_inbox(three_items());
    let (model, effects) = feed(model, [code(KeyCode::Down), key('d')]);
    let out = inbox::dismiss(&held(three_items()), &item_id("tg-1-902")).expect("a dismiss");
    assert_eq!(publishes(&effects), vec![publish_of(out.clone())]);
    let (model, _) = step(model, Input::Answer(publish_of(out), ok()));
    assert_eq!(model.note(), Some("dismissed"));
}

#[test]
fn a_second_key_during_a_send_is_refused() {
    // The first item's send is out; the hub has not answered, so the item
    // still shows unsorted.
    let sending = || {
        let (model, effects) = step(in_inbox(three_items()), key('1'));
        (model, publishes(&effects).remove(0))
    };
    for second in [key('2'), key('d')] {
        let (refused, effects) = step(sending().0, second);
        assert!(publishes(&effects).is_empty(), "{effects:?}");
        let error = refused.error().expect("the foot says why");
        assert!(error.contains("not answered"), "{error}");
    }
    // Another item is free to go meanwhile.
    let (_, effects) = feed(sending().0, [code(KeyCode::Down), key('2')]);
    assert_eq!(publishes(&effects).len(), 1, "{effects:?}");
    // The chain's end, failed or answered, frees the item.
    let (model, first) = sending();
    let (failed, _) = step(model, Input::Answer(first, Reply::Failed("down".into())));
    let (_, effects) = step(failed, key('2'));
    assert_eq!(publishes(&effects).len(), 1, "{effects:?}");
    let (mut model, mut next) = sending();
    loop {
        let (answered, effects) = step(model, Input::Answer(next, ok()));
        model = answered;
        match publishes(&effects).pop() {
            Some(op) => next = op,
            None => break,
        }
    }
    let (_, effects) = step(model, key('d'));
    assert_eq!(publishes(&effects).len(), 1, "{effects:?}");
}

#[test]
fn a_send_stuck_to_an_ended_project_can_go_elsewhere() {
    let id = item_id("tg-1-901");
    let sending = vec![intake(
        "tg-1-901",
        &inbox::Intake::Sending {
            item: reel(),
            to: p("/c"),
        },
    )];
    let unsorted = held(vec![intake("tg-1-901", &inbox::Intake::Unsorted(reel()))]);
    let released = inbox::release(&held(sending.clone()), &id).expect("a release");
    let ended = || {
        let model = in_inbox(sending.clone());
        step(model, Input::Watched(Event::Ended(p("/c")))).0
    };
    // `godel` is first now `content-creation` is gone.
    let (_, effects) = step(ended(), key('1'));
    let mut out = released.clone();
    out.extend(inbox::send(&unsorted, &id, &p("/g"), NOW).expect("a send"));
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
    let (_, effects) = step(ended(), key('d'));
    let mut out = released;
    out.extend(inbox::dismiss(&unsorted, &id).expect("a dismiss"));
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
    // A send to a project still in the tree is not released.
    let (_, effects) = step(in_inbox(sending), key('d'));
    assert!(publishes(&effects).is_empty(), "{effects:?}");
}

#[test]
fn no_release_before_the_tree_is_known() {
    // The inbox is live but the tree is not: a `Sending` row's project is
    // not in the tree only because the tree has not come yet.
    let mut inputs = vec![
        viewed(&["/"]),
        intake(
            "tg-1-901",
            &inbox::Intake::Sending {
                item: reel(),
                to: p("/c"),
            },
        ),
    ];
    inputs.push(Input::Inbox(hub::Event::Live(hub::Seq(1))));
    inputs.extend([prefix(), key('i'), Input::Tick(NOW)]);
    let model = feed(begun(), inputs).0;
    assert!(
        matches!(model.mode(), Mode::Inbox { .. }),
        "{:?}",
        model.mode()
    );
    let (model, effects) = step(model, key('d'));
    assert!(publishes(&effects).is_empty(), "{effects:?}");
    assert_eq!(model.error(), Some("the projects are not loaded yet"));
}

#[test]
fn a_project_gone_from_the_tree_is_not_offered() {
    let model = in_inbox(three_items());
    let (model, _) = step(model, Input::Watched(Event::Ended(p("/c"))));
    // `content-creation` is gone: `godel` is first now, and there is no third.
    let (model, effects) = step(model, key('3'));
    assert!(publishes(&effects).is_empty(), "{effects:?}");
    let (_, effects) = step(model, key('1'));
    let out =
        inbox::send(&held(three_items()), &item_id("tg-1-901"), &p("/g"), NOW).expect("a send");
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
}

#[test]
fn a_slash_filters_the_projects_and_enter_sends_to_the_first_match() {
    let model = in_inbox(three_items());
    let (model, effects) = feed(model, [key('/'), key('J'), key('o')]);
    assert!(publishes(&effects).is_empty());
    let (model, effects) = step(model, code(KeyCode::Enter));
    let out =
        inbox::send(&held(three_items()), &item_id("tg-1-901"), &p("/j"), NOW).expect("a send");
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
    assert!(matches!(model.mode(), Mode::Inbox { .. }));
    // Esc leaves the filter for the inbox, and no match sends nothing.
    let (model, effects) = feed(in_inbox(three_items()), [key('/'), key('x')]);
    assert!(publishes(&effects).is_empty());
    let (model, _) = step(model, code(KeyCode::Esc));
    assert_eq!(*model.mode(), Mode::Inbox { selected: 0 });
    let (model, effects) = feed(model, [key('/'), key('z'), code(KeyCode::Enter)]);
    assert!(publishes(&effects).is_empty());
    assert_eq!(
        model.error(),
        Some("no project matches z; nothing was sent")
    );
    // An empty filter matches every label: it sends nothing, and says so.
    for typed in [&[][..], &[key(' '), key(' ')]] {
        let model = in_inbox(three_items());
        let (model, _) = step(model, key('/'));
        let (model, _) = feed(model, typed.iter().cloned());
        let (model, effects) = step(model, code(KeyCode::Enter));
        assert!(publishes(&effects).is_empty(), "{typed:?}");
        assert_eq!(*model.mode(), Mode::Inbox { selected: 0 });
        assert_eq!(
            model.error(),
            Some("type part of a project's name; nothing was sent")
        );
    }
}

#[test]
fn the_selection_stays_on_its_item_as_items_arrive() {
    let model = in_inbox(three_items());
    let (model, _) = step(model, code(KeyCode::Down));
    assert_eq!(*model.mode(), Mode::Inbox { selected: 1 });
    let newer = intake(
        "tg-1-903",
        &inbox::Intake::Unsorted(item(inbox::Source::Telegram, "newest", &[], 0)),
    );
    let (model, _) = step(model, newer);
    assert_eq!(*model.mode(), Mode::Inbox { selected: 2 });
    let (_, effects) = step(model, key('d'));
    let out = inbox::dismiss(&held(three_items()), &item_id("tg-1-902")).expect("a dismiss");
    assert_eq!(publishes(&effects), vec![publish_of(out)]);
}

/// The menu says how many items wait and whether the bot is stopped: the
/// key guide's `i` the count, the foot beside it the bot; the foot that
/// stands for the guide on a small terminal both, on its `i`.
#[test]
fn a_stopped_intake_is_shown() {
    use mux_frontend_tui::logic::chrome::{
        BOT_STOPPED, MENU_ITEMS, command_of, foot_note, guide_rect, guide_text, words,
    };
    let i = MENU_ITEMS
        .iter()
        .find(|item| item.key == "i")
        .expect("the menu's i");
    let guide_i = |model: &Model| guide_text(model, command_of('i').expect("i")).1;
    let running = feed(with_inbox(RUNNING, three_items()), [prefix()]).0;
    assert!(!guide_rect(&running).is_empty(), "the guide shows");
    assert_eq!(guide_i(&running), " inbox 3 ");
    assert_eq!(foot_note(&running), None);
    assert_eq!(words(&running, i), "inbox 3");
    assert!(!running.intake_stopped());
    let exited = Status::Exited(Code::Exit(1));
    let stopped = feed(with_inbox(exited, three_items()), [prefix()]).0;
    assert_eq!(guide_i(&stopped), " inbox 3 ");
    assert_eq!(foot_note(&stopped), Some(BOT_STOPPED));
    assert_eq!(words(&stopped, i), "inbox 3, bot stopped");
    assert!(stopped.intake_stopped());
    let saved = with_inbox(Status::Saved, Vec::new());
    assert!(saved.intake_stopped());
}

#[test]
fn r_runs_the_intake() {
    let stopped = with_inbox(Status::Exited(Code::Exit(1)), three_items());
    let (_, effects) = feed(stopped, [prefix(), key('i'), key('r')]);
    assert!(
        calls(&effects).contains(&Op::Run {
            path: p("/inbox"),
            size: None
        }),
        "{effects:?}"
    );
    let (_, effects) = feed(in_inbox(three_items()), [key('r')]);
    assert!(
        !calls(&effects)
            .iter()
            .any(|op| matches!(op, Op::Run { .. })),
        "a running intake is not run again: {effects:?}"
    );
}

#[test]
fn esc_leaves_the_inbox() {
    let (model, effects) = step(in_inbox(three_items()), code(KeyCode::Esc));
    assert_eq!(*model.mode(), Mode::Work);
    assert!(sends(&effects).is_empty(), "no key reaches a process");
}

#[test]
fn enter_opens_the_link() {
    let (_, effects) = step(in_inbox(three_items()), code(KeyCode::Enter));
    assert!(
        effects.contains(&Effect::Open("https://instagram.com/reel/Cx1".into())),
        "{effects:?}"
    );
    let (_, effects) = feed(
        in_inbox(three_items()),
        [code(KeyCode::Down), code(KeyCode::Enter)],
    );
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Open(_))),
        "an item with no link opens nothing"
    );
    for link in ["file:///etc/passwd", "-a Calculator", "javascript:alert(1)"] {
        let odd = intake(
            "tg-1-904",
            &inbox::Intake::Unsorted(item(inbox::Source::Telegram, "odd", &[link], 0)),
        );
        let (_, effects) = feed(in_inbox(vec![odd]), [code(KeyCode::Enter)]);
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::Open(_))),
            "{link} is no web page"
        );
    }
}

#[test]
fn the_inbox_holds_only_its_topics_and_is_made_again_when_lost() {
    let model = with_inbox(RUNNING, three_items());
    let status = wire::Topic::new(p("/g/s"), wire::Name::parse("status").expect("a name"));
    let (model, _) = step(model, inboxed(status, serde_json::json!({"state": "idle"})));
    assert_eq!(model.inbox(), &held(three_items()));
    let (model, effects) = step(model, Input::Lost(Held::Inbox));
    assert!(effects.contains(&Effect::Wake(0)), "{effects:?}");
    let (model, _) = step(model, Input::Tick(NOW));
    let (model, effects) = step(model, Input::Tick(NOW + 1000));
    assert!(
        effects.contains(&Effect::Call(Op::WatchInbox)),
        "{effects:?}"
    );
    // What comes again is taken whole at `Live`: the third went meanwhile.
    let mut again = three_items();
    again.pop();
    let (model, _) = feed(model, again.clone());
    assert_eq!(model.inbox(), &held(three_items()), "kept until Live");
    let (model, _) = step(model, Input::Inbox(hub::Event::Live(hub::Seq(2))));
    assert_eq!(model.inbox(), &held(again));
}
