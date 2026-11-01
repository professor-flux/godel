//! The frontend's `step`: inputs in, effects out.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux::View;
use mux_frontend_tui::{
    Effect, Field, Held, Input, Mode, Model, Op, PREFIX, PaneState, Reply, TermSize, start, step,
};
use proptest::prelude::*;
use wire::Path;
use workspaces::{
    Code, Command, Event, Folder, Kind, MAX_COLS, MAX_ROWS, Output, Process, Size, Status,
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
        command: sh(),
        status,
        kind: Kind::Plain,
        folder: Folder::parse("/work").expect("a folder"),
    }))
}

fn session(path: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        command: Command::new("claude"),
        status: RUNNING,
        kind: Kind::Session,
        folder: opened(),
    }))
}

fn start_answered(path: &str, kind: Kind, reply: Reply) -> Input {
    let op = Op::Start {
        path: p(path),
        command: Command::new("claude"),
        kind,
        folder: None,
        size: None,
    };
    Input::Answer(op, reply)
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
    let json = serde_json::json!({ "tabs": tabs });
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
    for part in ["hub", "workspaces", "mux", "bridge", "daemon", "board"] {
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

    let (_, effects) = feed(model, [Input::Paste("hi".into())]);
    assert_eq!(sends(&effects), vec![(p("/b"), b"hi".to_vec())]);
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
        Just(Reply::Value(serde_json::json!({ "tabs": ["/", "/x"] }))),
        Just(Reply::Refused("Exists".into())),
        Just(Reply::Refused("NotReading".into())),
        Just(Reply::Failed("down".into())),
    ];
    let held = prop_oneof![
        path.clone().prop_map(Held::Attach),
        Just(Held::Tree),
        Just(Held::View),
    ];
    prop_oneof![
        prop::sample::select(vec![vec!["/"], vec!["/", "/x"], vec!["/x", "/"]])
            .prop_map(|tabs| viewed(&tabs)),
        (other.clone(), status).prop_map(|(path, status)| Input::Watched(Event::Changed(
            Process {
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
            'a', 'p', 'f', 'c', 't', 'n', 's', 'r', 'e', 'q', 'y', 'x', ' '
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
            let effects;
            (model, effects) = step(model, input);
            let ends = calls(&effects).into_iter().filter(|op| matches!(op, Op::End(_))).count();
            if ends > 0 {
                prop_assert!(is_y && matches!(was, Mode::Confirm(_)), "an End from {:?}", was);
            }
            if matches!(model.mode(), Mode::Confirm(_)) {
                prop_assert!(
                    is_e && matches!(was, Mode::Prefix | Mode::InPanel | Mode::Confirm(_)),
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
        path,
        command,
        size,
        ..
    } = &started[0]
    else {
        unreachable!()
    };
    assert_eq!(path, &p("/shell"));
    assert_eq!(command, &Command::new("bash").arg("-l"));
    assert_eq!(model.focus(), Some(&p("/a")));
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
        error.starts_with("open /a answered what is not a view"),
        "{error}"
    );
}

/// An `open`'s answer never rolls the view back: a newer view watched first
/// is kept, and the opened tab shows once a watched view holds it.
#[test]
fn an_open_answer_keeps_a_newer_view() {
    let (model, _) = showing(&[("/y", RUNNING), ("/z", RUNNING)]);
    let older = serde_json::json!({ "tabs": ["/", "/y"] });
    let (model, _) = feed(
        model,
        [
            viewed(&["/", "/y", "/z"]),
            Input::Answer(Op::Open(p("/y")), Reply::Value(older.clone())),
        ],
    );
    assert_eq!(model.view().tabs(), &[p("/"), p("/y"), p("/z")]);
    assert_eq!(model.shown(), Some(&p("/y")));

    // The answer first: the tab shows when the watch brings it.
    let (model, _) = showing(&[("/y", RUNNING)]);
    let (model, _) = feed(
        model,
        [Input::Answer(Op::Open(p("/y")), Reply::Value(older))],
    );
    assert_eq!(model.view().tabs(), &[p("/")]);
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
/// them: `NotRunning` of an attach draws the pane saved, `Unknown` takes the
/// process as ended.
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
            Input::Answer(Op::Attach(p("/b")), refused(workspaces::Refused::Unknown)),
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
                serde_json::from_value(serde_json::json!({"tabs": ["/", "/y", "/z"]}))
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
    assert_eq!(model.pending(), Some(&p("/b")));
    let (model, _) = feed(
        model,
        [Input::Answer(start, Reply::Refused("Exists".into()))],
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
fn a_session_starts_with_the_opened_folder_and_opens_its_tab() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let mut inputs = vec![prefix(), key('a')];
    inputs.extend("api".chars().map(key));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let name = wire::Segment::new("api").expect("a name");
    assert_eq!(
        model.mode(),
        &Mode::Line(Field::SessionFolder(name), "/work".into())
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(model.pending(), Some(&p("/api")));
    assert!(calls(&effects).iter().any(|op| matches!(
        op,
        Op::Start { path, kind: Kind::Session, folder: Some(f), .. }
            if *path == p("/api") && *f == opened()
    )));
    let value = Reply::Value(serde_json::Value::Null);
    let (model, effects) = feed(model, [start_answered("/api", Kind::Session, value)]);
    assert_eq!(calls(&effects), vec![Op::Open(p("/api"))]);
    let opened_view = serde_json::json!({ "tabs": ["/", "/api"] });
    let answer = Input::Answer(Op::Open(p("/api")), Reply::Value(opened_view));
    let (model, _) = feed(model, [answer, viewed(&["/", "/api"]), session("/api")]);
    assert_eq!(model.shown(), Some(&p("/api")));
}

#[test]
fn a_bad_session_name_starts_nothing() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let inputs = [prefix(), key('a'), key('/'), code(KeyCode::Enter)];
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    assert!(
        model
            .error()
            .is_some_and(|e| e.contains("not a session name"))
    );
}

#[test]
fn a_refused_session_leaves_no_tab_and_no_pending() {
    let (model, _) = showing(&[("/a", RUNNING)]);
    let inputs = [
        prefix(),
        key('a'),
        key('s'),
        code(KeyCode::Enter),
        code(KeyCode::Enter),
    ];
    let (model, _) = feed(model, inputs);
    assert_eq!(model.pending(), Some(&p("/s")));
    let refused = Reply::Refused("Exists".into());
    let (model, effects) = feed(model, [start_answered("/s", Kind::Session, refused)]);
    assert_eq!(model.pending(), None);
    assert_eq!(calls(&effects), vec![]);
    assert!(model.error().is_some_and(|e| e.contains("Exists")));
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
    let (model, _) = feed(model, inputs);
    assert_eq!(model.focus(), Some(&p("/a")));
    assert_eq!(model.pending(), Some(&p("/b")));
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
    let (model, _) = showing(&[("/a", RUNNING)]);
    let inputs = [
        prefix(),
        key('a'),
        key('s'),
        code(KeyCode::Enter),
        code(KeyCode::Enter),
    ];
    let (model, _) = feed(model, inputs);
    let (model, _) = feed(model, [viewed(&["/", "/s"])]);
    assert_eq!(model.tabs().len(), 2);
    let (model, _) = feed(model, [session("/s")]);
    assert_eq!(model.pending(), None);
    assert_eq!(model.tabs().len(), 2);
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
