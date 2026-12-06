//! The form of a new session or project: one box, every field filled in.

use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use mux_frontend_tui::{
    Agent, Effect, FormField, FormKind, Input, Mode, Model, Op, PREFIX, TermSize, session_name,
    start, step,
};
use wire::Path;
use workspaces::{Command, Event, Folder, Kind, Label, Process, Project, Status};

const TERM: TermSize = TermSize { rows: 24, cols: 80 };

fn p(text: &str) -> Path {
    Path::parse(text).expect("a path")
}

fn folder(text: &str) -> Folder {
    Folder::parse(text).expect("a folder")
}

fn key(c: char) -> Input {
    Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn code(code: KeyCode) -> Input {
    Input::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// Shift+Tab, as the user's terminal reports it.
fn back_tab() -> Input {
    Input::Key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT))
}

fn prefix() -> Input {
    Input::Key(PREFIX)
}

fn typed(text: &str) -> Vec<Input> {
    text.chars().map(key).collect()
}

/// What a session of `agent` runs.
fn bridge(agent: &str) -> Command {
    Command::new("godel").arg("bridge").arg(agent)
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
    let tabs: Vec<_> = tabs
        .iter()
        .map(|t| serde_json::json!({"path": t}))
        .collect();
    let json = serde_json::json!({ "tabs": tabs });
    Input::Viewed(serde_json::from_value(json).expect("a view"))
}

fn project(path: &str, label: &str, at: &str) -> Input {
    Input::Watched(Event::Project(Project {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        folder: folder(at),
    }))
}

/// A running session at `path`, labelled `label`, in folder `at`.
fn session(path: &str, label: &str, at: &str) -> Input {
    Input::Watched(Event::Changed(Process {
        path: p(path),
        label: Label::parse(label).expect("a label"),
        command: bridge("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: folder(at),
    }))
}

/// A frontend opened at `/work`, showing the tab of project `/g`, labelled
/// `dev`, in folder `/repo`, with `sessions`, each a path and a label, in
/// it.
fn in_project(sessions: &[(&str, &str)]) -> Model {
    let begun = start("main", false, TERM, folder("/work"))
        .expect("a view starts")
        .0;
    let mut inputs = vec![viewed(&["/g", "/"]), project("/g", "dev", "/repo")];
    inputs.extend(
        sessions
            .iter()
            .map(|(at, label)| session(at, label, "/repo")),
    );
    inputs.push(Input::Watched(Event::Live));
    feed(begun, inputs).0
}

/// The start among `effects`, if any.
fn the_start(effects: &[Effect]) -> Option<Op> {
    calls(effects)
        .into_iter()
        .find(|op| matches!(op, Op::Start { .. }))
}

/// The agent the form offers.
fn offered(model: &Model) -> &'static str {
    model.form().expect("a form").agent.name()
}

fn agents(names: &[&'static str]) -> BTreeSet<&'static str> {
    names.iter().copied().collect()
}

/// The agent named `name`.
fn agent(name: &str) -> Agent {
    Agent::all()
        .into_iter()
        .find(|a| a.name() == name)
        .expect("an agent")
}

#[test]
fn a_session_starts_with_two_keys_after_the_prefix() {
    let (model, effects) = feed(in_project(&[]), [prefix(), key('a')]);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("a form");
    assert_eq!(form.kind, FormKind::Session(p("/g")));
    assert_eq!(form.agent.name(), "claude");
    assert_eq!(form.folder, "/repo");
    assert_eq!(form.name, "claude-1");
    assert_eq!(form.at, FormField::Agent);
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    let Some(Op::Start {
        parent,
        label,
        command,
        kind,
        folder: at,
        ..
    }) = the_start(&effects)
    else {
        panic!("a start: {effects:?}")
    };
    assert_eq!((parent, label.as_str()), (p("/g"), "claude-1"));
    assert_eq!((command, kind), (bridge("claude"), Kind::Session));
    assert_eq!(at, Some(folder("/repo")));
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn the_name_follows_the_agent_until_typed() {
    let (model, _) = feed(in_project(&[]), [prefix(), key('a'), code(KeyCode::Right)]);
    let form = model.form().expect("a form");
    assert_eq!((form.agent.name(), form.name.as_str()), ("pi", "pi-1"));
    assert!(!form.named);
    let mut inputs = vec![code(KeyCode::Tab), code(KeyCode::Tab), key('x')];
    inputs.extend([back_tab(), back_tab(), code(KeyCode::Right)]);
    let (model, _) = feed(model, inputs.drain(..3));
    let form = model.form().expect("a form");
    assert_eq!(form.at, FormField::Name);
    assert_eq!(form.name, "pi-1x");
    assert!(form.named);
    let (model, _) = feed(model, inputs);
    let form = model.form().expect("a form");
    assert_eq!(form.at, FormField::Agent);
    assert_eq!(
        (form.agent.name(), form.name.as_str()),
        ("opencode", "pi-1x")
    );
}

#[test]
fn the_default_name_skips_labels_the_project_has() {
    let model = in_project(&[("/g/k1", "claude-1"), ("/g/k3", "claude-3")]);
    assert_eq!(session_name(&model, &p("/g"), agent("claude")), "claude-2");
    assert_eq!(session_name(&model, &p("/g"), agent("pi")), "pi-1");
    let (model, _) = feed(model, [prefix(), key('a')]);
    assert_eq!(model.form().expect("a form").name, "claude-2");
}

#[test]
fn an_agent_not_found_is_skipped_and_said() {
    let model = in_project(&[]).with_agents_found(agents(&["claude", "codex"]));
    assert!(model.agent_found(agent("claude")));
    assert!(!model.agent_found(agent("pi")));
    assert!(!model.agent_found(agent("opencode")));
    let (model, _) = feed(model, [prefix(), key('a'), code(KeyCode::Right)]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [key('p')]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "claude", "round from the last");
    // Two agents share `c`: the letter goes round them.
    let (model, _) = feed(model, [key('c')]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [key('c')]);
    assert_eq!(offered(&model), "claude");

    // The agent last started is not offered when it is not found.
    let model = in_project(&[]).with_agents_found(agents(&["opencode"]));
    let (model, _) = feed(model, [prefix(), key('a')]);
    assert_eq!(offered(&model), "opencode");
    assert_eq!(model.form().expect("a form").name, "opencode-1");
}

#[test]
fn with_no_agent_found_the_form_says_so_and_starts_nothing() {
    let model = in_project(&[]).with_agents_found(BTreeSet::new());
    let inputs = [
        prefix(),
        key('a'),
        code(KeyCode::Right),
        code(KeyCode::Enter),
    ];
    let (model, effects) = feed(model, inputs);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(
        form.error.as_deref(),
        Some("no agent found on PATH: claude, pi, opencode, codex")
    );
    // The next key takes the reason away.
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").error, None);
}

#[test]
fn a_bad_name_keeps_the_form_open() {
    let mut inputs = vec![prefix(), key('a'), code(KeyCode::Tab), code(KeyCode::Tab)];
    inputs.extend((0.."claude-1".len()).map(|_| code(KeyCode::Backspace)));
    inputs.push(code(KeyCode::Enter));
    let (model, effects) = feed(in_project(&[]), inputs);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(form.name, "");
    let error = form.error.as_deref().expect("why");
    assert!(error.contains("not a name: 1 to 64 characters"), "{error}");
    assert_eq!(model.error(), None, "said in the form, not at the foot");

    // An unseen character, as workspaces checks it.
    let (model, effects) = feed(
        model,
        [Input::Paste("\u{200b}".into()), code(KeyCode::Enter)],
    );
    assert_eq!(calls(&effects), vec![]);
    let error = model.form().and_then(|f| f.error.clone()).expect("why");
    assert!(error.contains("unseen"), "{error}");
    // A control character pasted is dropped, as at the foot.
    let mut inputs = vec![code(KeyCode::Backspace), Input::Paste("a\u{7}b".into())];
    inputs.push(code(KeyCode::Enter));
    let (_, effects) = feed(model, inputs);
    let Some(Op::Start { label, .. }) = the_start(&effects) else {
        panic!("a start: {effects:?}")
    };
    assert_eq!(label.as_str(), "ab");
}

/// The form offers the agent of the last session this frontend asked to
/// start, `claude` until it asks; an agent picked and then cancelled is not
/// kept.
#[test]
fn the_agent_last_started_is_offered_first() {
    let cancelled = [prefix(), key('a'), code(KeyCode::Right), code(KeyCode::Esc)];
    let (model, effects) = feed(in_project(&[]), cancelled);
    assert_eq!((calls(&effects), model.mode()), (vec![], &Mode::Work));
    let (model, _) = feed(model, [prefix(), key('a')]);
    assert_eq!(offered(&model), "claude");
    let (model, effects) = feed(model, [code(KeyCode::Right), code(KeyCode::Enter)]);
    let started = the_start(&effects);
    assert!(matches!(started, Some(Op::Start { command, .. }) if command == bridge("pi")));
    let (model, _) = feed(model, [prefix(), key('a')]);
    assert_eq!(offered(&model), "pi");
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    let started = the_start(&effects);
    assert!(matches!(started, Some(Op::Start { command, .. }) if command == bridge("pi")));
}

#[test]
fn esc_cancels_the_form() {
    let mut inputs = vec![prefix(), key('a'), code(KeyCode::Tab)];
    inputs.extend(typed("/elsewhere"));
    inputs.push(code(KeyCode::Esc));
    let (model, effects) = feed(in_project(&[]), inputs);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
    assert_eq!(model.form(), None);
}

/// The agent field is picked, never typed: a key that picks nothing, a
/// Backspace and a paste leave it and the other fields as they are.
#[test]
fn the_agent_is_picked_not_typed() {
    let inputs = [
        prefix(),
        key('a'),
        key('x'),
        code(KeyCode::Backspace),
        Input::Paste("codex".into()),
    ];
    let (model, effects) = feed(in_project(&[]), inputs);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("a form");
    assert_eq!(form.agent.name(), "claude");
    assert_eq!(
        (form.folder.as_str(), form.name.as_str()),
        ("/repo", "claude-1")
    );
    // Round the list both ways.
    let (model, _) = feed(model, [code(KeyCode::Left)]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [code(KeyCode::Right), code(KeyCode::Right)]);
    assert_eq!(offered(&model), "pi");
    let (model, _) = feed(model, [key('o')]);
    assert_eq!(offered(&model), "opencode");
}
