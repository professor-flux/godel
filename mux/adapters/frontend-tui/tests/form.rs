//! The form of a new session or project: one box, every field filled in.

use std::collections::BTreeSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use mux_frontend_tui::logic::chrome::{FormRow, agent_spans, form_rect, form_rows};
use mux_frontend_tui::logic::form::picked_row;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use std::path::PathBuf;

use mux_frontend_tui::{
    Agent, Choice, Effect, FormField, FormKind, Held, Input, Mode, Model, Op, PREFIX, TermSize,
    draw, expand, folder_choices, folder_missing, session_name, start, step,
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
        Some("no agent found on PATH: claude, pi, opencode, codex, agy")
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

/// A name a sibling has keeps the form open, saying so in it, and calls
/// nothing: a session's in its project, a project's beside the others.
#[test]
fn a_name_taken_keeps_the_form_open() {
    let mut inputs = vec![prefix(), key('a'), code(KeyCode::Tab), code(KeyCode::Tab)];
    inputs.extend([code(KeyCode::Backspace), key('1'), code(KeyCode::Enter)]);
    let (model, effects) = feed(in_project(&[("/g/k1", "claude-1")]), inputs);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(
        form.error.as_deref(),
        Some("\"claude-1\" is taken: pick another name")
    );
    // A label below another session is no sibling.
    let model = in_project(&[("/g/k1", "lead"), ("/g/k1/k2", "other")]);
    let mut inputs = vec![prefix(), key('a'), code(KeyCode::Tab), code(KeyCode::Tab)];
    inputs.extend((0.."claude-1".len()).map(|_| code(KeyCode::Backspace)));
    inputs.extend(typed("other"));
    inputs.push(code(KeyCode::Enter));
    let (_, effects) = feed(model, inputs);
    assert!(the_start(&effects).is_some(), "{effects:?}");

    let model = feed(at_root(), [project("/h", "work", "/srv")]).0;
    let (model, effects) = feed(model, [prefix(), key('w'), code(KeyCode::Enter)]);
    assert_eq!(the_make(&effects), None);
    let form = model.form().expect("the form stays");
    assert_eq!(
        form.error.as_deref(),
        Some("\"work\" is taken: pick another name")
    );
}

/// A start asked and not yet in the tree claims its name, so a second form
/// at once offers the next; a refusal gives it back.
#[test]
fn a_start_under_way_takes_its_name() {
    let (model, effects) = feed(in_project(&[]), [prefix(), key('a'), code(KeyCode::Enter)]);
    let start = the_start(&effects).expect("a start");
    let (model, _) = feed(model, [prefix(), key('a')]);
    assert_eq!(model.form().expect("a form").name, "claude-2");
    let (model, effects) = feed(model, [code(KeyCode::Tab), code(KeyCode::Tab)]);
    assert_eq!(calls(&effects), vec![]);
    let (model, _) = feed(model, [code(KeyCode::Esc)]);
    let refused = Input::Answer(start, mux_frontend_tui::Reply::Refused("Taken".into()));
    let (model, _) = feed(model, [refused, prefix(), key('a')]);
    assert_eq!(model.form().expect("a form").name, "claude-1");

    // Once the tree shows it, the tree holds the name; once it goes, it is
    // free.
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    let start = the_start(&effects).expect("a start");
    let value = serde_json::to_value(Process {
        path: p("/g/k1"),
        label: Label::parse("claude-1").expect("a label"),
        command: bridge("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: folder("/repo"),
    })
    .expect("a value");
    let answered = Input::Answer(start, mux_frontend_tui::Reply::Value(value));
    let shown = session("/g/k1", "claude-1", "/repo");
    let gone = Input::Watched(Event::Ended(p("/g/k1")));
    let (model, _) = feed(model, [answered, shown, prefix(), key('a')]);
    assert_eq!(model.form().expect("a form").name, "claude-2");
    let (model, _) = feed(model, [code(KeyCode::Esc), gone, prefix(), key('a')]);
    assert_eq!(model.form().expect("a form").name, "claude-1");
}

/// A start answered that the tree never showed, as when the watch was lost
/// and the session ended before it came back, claims its name no more once
/// a fresh tree arrives; a start still under way then keeps its claim.
#[test]
fn a_fresh_tree_ends_the_claims_of_starts_answered() {
    use KeyCode::{Backspace, Char, Enter, Tab};
    let (model, effects) = feed(in_project(&[]), [prefix(), key('a'), code(KeyCode::Enter)]);
    let first = the_start(&effects).expect("a start");
    let value = serde_json::to_value(Process {
        path: p("/g/k1"),
        label: Label::parse("claude-1").expect("a label"),
        command: bridge("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: folder("/repo"),
    })
    .expect("a value");
    let answered = Input::Answer(first, mux_frontend_tui::Reply::Value(value));
    // A second start, not answered yet.
    let (model, effects) = feed(model, [answered, prefix(), key('a'), code(KeyCode::Enter)]);
    assert!(the_start(&effects).is_some(), "{effects:?}");
    let resync = [
        Input::Lost(Held::Tree),
        Input::Watched(Event::Project(Project {
            path: p("/g"),
            label: Label::parse("dev").expect("a label"),
            folder: folder("/repo"),
        })),
        Input::Watched(Event::Live),
    ];
    let (model, _) = feed(model, resync);
    let (model, _) = feed(model, [prefix(), key('a')]);
    // claude-1 is free; claude-2 is still under way.
    assert_eq!(model.form().expect("a form").name, "claude-1");
    let keys = [Tab, Tab, Backspace, Char('2'), Enter].map(code);
    let (model, effects) = feed(model, keys);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(
        model.form().expect("the form stays").error.as_deref(),
        Some("\"claude-2\" is taken: pick another name")
    );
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
    assert_eq!(offered(&model), "agy");
    let (model, _) = feed(model, [code(KeyCode::Left)]);
    assert_eq!(offered(&model), "codex");
    let (model, _) = feed(model, [code(KeyCode::Right), code(KeyCode::Right)]);
    assert_eq!(offered(&model), "claude");
    let (model, _) = feed(model, [code(KeyCode::Right)]);
    assert_eq!(offered(&model), "pi");
    let (model, _) = feed(model, [key('A')]);
    assert_eq!(offered(&model), "agy");
    let (model, _) = feed(model, [key('p')]);
    assert_eq!(offered(&model), "pi");
    let (model, _) = feed(model, [key('o')]);
    assert_eq!(offered(&model), "opencode");
}

/// A frontend opened at `/home/u/here`, showing the tab of project `/g`,
/// labelled `dev`, in folder `/repo`, with a session in `/repo`; and project
/// `/h`, in folder `/work`, with a session in `/work/x`.
fn with_known() -> Model {
    let begun = start("main", false, TERM, folder("/home/u/here"))
        .expect("a view starts")
        .0;
    let inputs = [
        viewed(&["/g", "/h", "/"]),
        project("/g", "dev", "/repo"),
        project("/h", "api", "/work"),
        session("/g/k1", "claude-1", "/repo"),
        session("/h/k2", "claude-1", "/work/x"),
        Input::Watched(Event::Live),
    ];
    feed(begun, inputs).0
}

/// The keys to the folder field of a new session's form.
fn to_folder() -> Vec<Input> {
    vec![prefix(), key('a'), code(KeyCode::Tab)]
}

/// The choices the form at hand lists, each a path and a hint.
fn choices(model: &Model) -> Vec<(String, Option<&'static str>)> {
    let form = model.form().expect("a form");
    (folder_choices(model, form).into_iter())
        .map(|Choice { path, hint }| (path, hint))
        .collect()
}

/// The paths the form at hand lists.
fn listed(model: &Model) -> Vec<String> {
    choices(model).into_iter().map(|(path, _)| path).collect()
}

/// The listings `effects` ask for, each a folder and the start of the
/// names asked for.
fn lists(effects: &[Effect]) -> Vec<(String, String)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::List { dir, start } => Some((dir.display().to_string(), start.clone())),
            _ => None,
        })
        .collect()
}

/// A listing of `dir` asked for names starting `start`.
fn asked(dir: &str, start: &str) -> (String, String) {
    (dir.to_string(), start.to_string())
}

/// The edges' answer of a listing of `dir`, of folders `entries`.
fn answer(dir: &str, entries: Option<&[&str]>) -> Input {
    answer_from(dir, "", entries)
}

/// The edges' answer of a listing of `dir`, of folders starting `start`.
fn answer_from(dir: &str, start: &str, entries: Option<&[&str]>) -> Input {
    Input::Listed {
        dir: PathBuf::from(dir),
        start: start.to_string(),
        real: PathBuf::from(dir),
        entries: entries.map(|e| e.iter().map(ToString::to_string).collect()),
    }
}

/// The folder of the start among `effects`.
fn started_in(effects: &[Effect]) -> Option<String> {
    match the_start(effects)? {
        Op::Start {
            folder: Some(at), ..
        } => Some(at.as_path().display().to_string()),
        _ => None,
    }
}

fn owned(paths: &[&str]) -> Vec<String> {
    paths.iter().map(ToString::to_string).collect()
}

#[test]
fn the_folder_list_offers_known_folders_first() {
    let expected = vec![
        ("/repo".to_string(), Some("(project)")),
        ("/work".to_string(), None),
        ("/work/x".to_string(), None),
        ("/home/u/here".to_string(), Some("(here)")),
    ];
    // Before a key is typed in it, the field shows the project's folder and
    // lists every folder known, the project's picked.
    let (model, _) = feed(with_known(), to_folder());
    let form = model.form().expect("a form");
    assert_eq!(
        (form.folder.as_str(), form.picked.as_deref()),
        ("/repo", None)
    );
    assert_eq!(choices(&model), expected);
    // Cleared, the same.
    let (model, effects) = feed(model, [code(KeyCode::Backspace)]);
    assert_eq!(model.form().expect("a form").folder, "");
    assert_eq!(choices(&model), expected);
    assert_eq!(lists(&effects), vec![], "nothing typed to list");
    // The first key typed takes the place of the folder filled in.
    let (model, _) = feed(with_known(), [to_folder(), typed("w")].concat());
    assert_eq!(model.form().expect("a form").folder, "w");
}

#[test]
fn typing_filters_by_letters_in_order() {
    let (model, effects) = feed(with_known(), [to_folder(), typed("wx")].concat());
    assert_eq!(listed(&model), owned(&["/work/x"]));
    assert_eq!(lists(&effects), vec![], "letters are no path to list");
    let (model, _) = feed(with_known(), [to_folder(), typed("WX")].concat());
    assert_eq!(listed(&model), owned(&["/work/x"]), "case is ignored");
    let (model, _) = feed(with_known(), [to_folder(), typed("re")].concat());
    assert_eq!(listed(&model), owned(&["/repo", "/home/u/here"]));
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/repo".into()));
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn typing_a_path_lists_its_subfolders() {
    let (model, effects) = feed(with_known(), [to_folder(), typed("/work/")].concat());
    // Asked once each time the folder part changes, not on every key.
    assert_eq!(lists(&effects), vec![asked("/", ""), asked("/work", "")]);
    // A folder known is listed as typed before any listing comes.
    assert_eq!(listed(&model), owned(&["/work", "/work/x"]));
    let (model, _) = feed(model, [answer("/work", Some(&["a", "b"]))]);
    // The folder typed first, as a listing shows it is there, then the known
    // that match, then the listing's.
    assert_eq!(
        listed(&model),
        owned(&["/work", "/work/x", "/work/a", "/work/b"])
    );
    let (model, effects) = feed(model, typed("a"));
    assert_eq!(lists(&effects), vec![]);
    assert_eq!(listed(&model), owned(&["/work/a"]));
    // A dot asks for the hidden folders, which a listing of no start leaves
    // out.
    let (_, effects) = feed(model, [code(KeyCode::Backspace), key('.')]);
    assert_eq!(lists(&effects), vec![asked("/work", ".")]);
}

#[test]
fn tab_completes_the_common_part_and_arrows_pick() {
    let (model, _) = feed(with_known(), [to_folder(), typed("/work/pro")].concat());
    let listing = answer("/work", Some(&["project-a", "project-b", "other"]));
    let (model, _) = feed(model, [listing, code(KeyCode::Tab)]);
    let form = model.form().expect("a form");
    assert_eq!(
        (form.folder.as_str(), form.at),
        ("/work/project-", FormField::Folder)
    );
    assert_eq!(
        listed(&model),
        owned(&["/work/project-a", "/work/project-b"])
    );
    // None picked: the path typed is neither folder, so none is lit.
    let picked = |model: &Model| model.form().expect("a form").picked.clone();
    assert_eq!(picked(&model), None);
    let (model, _) = feed(model, [code(KeyCode::Down), code(KeyCode::Down)]);
    assert_eq!(picked(&model).as_deref(), Some("/work/project-b"));
    // Round the list both ways.
    let (model, _) = feed(model, [code(KeyCode::Down), code(KeyCode::Up)]);
    assert_eq!(picked(&model).as_deref(), Some("/work/project-b"));
    // Tab with nothing left to complete goes to the next field.
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").at, FormField::Name);
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/work/project-b".into()));

    // One folder left completes whole, into it, as a shell does.
    let (model, _) = feed(with_known(), [to_folder(), typed("/work/oth")].concat());
    let listing = answer("/work", Some(&["project-a", "other"]));
    let (model, effects) = feed(model, [listing, code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").folder, "/work/other/");
    assert_eq!(lists(&effects), vec![asked("/work/other", "")]);
}

#[test]
fn a_tilde_is_the_home() {
    assert_eq!(expand(Some("/home/u"), "~"), Some(PathBuf::from("/home/u")));
    assert_eq!(
        expand(Some("/home/u"), "~/code"),
        Some(PathBuf::from("/home/u/code"))
    );
    assert_eq!(expand(Some("/home/u"), "/srv"), Some(PathBuf::from("/srv")));
    assert_eq!(expand(Some("/home/u"), "code"), None);
    assert_eq!(expand(Some("/home/u"), "~other/code"), None);
    assert_eq!(expand(None, "~/code"), None);

    let model = with_known().with_user_home(Some("/home/u".into()));
    let (model, effects) = feed(model, [to_folder(), typed("~/code")].concat());
    // `~` alone is a folder of `/home`, as `/home/u` is.
    assert_eq!(
        lists(&effects),
        vec![asked("/home", "u"), asked("/home/u", "")]
    );
    // Not known to be there until its folder is listed.
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(the_start(&effects), None);
    assert!(
        !folder_missing(&model, model.form().expect("a form")),
        "still asked"
    );
    let (model, _) = feed(model, [answer("/home/u", Some(&["code", "here"]))]);
    assert_eq!(listed(&model)[0], "/home/u/code");
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/home/u/code".into()));
}

#[test]
fn a_folder_that_is_not_there_blocks_enter() {
    let (model, _) = feed(with_known(), [to_folder(), typed("/nope")].concat());
    let (model, effects) = feed(model, [answer("/", Some(&["work"])), code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(listed(&model), Vec::<String>::new());
    assert!(folder_missing(&model, form));

    // A folder under one that cannot be listed.
    let (model, _) = feed(with_known(), [to_folder(), typed("/gone/x")].concat());
    let (model, effects) = feed(model, [answer("/gone", None), code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert!(folder_missing(&model, model.form().expect("a form")));

    // A path not absolute, even when its letters match a folder known.
    let (model, effects) = feed(with_known(), [to_folder(), typed("o/k")].concat());
    assert_eq!(lists(&effects), vec![]);
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert!(folder_missing(&model, model.form().expect("a form")));
    let (model, _) = feed(with_known(), [to_folder(), typed("rel/path")].concat());
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    assert!(folder_missing(&model, model.form().expect("a form")));

    // A folder known is there before any listing.
    let (model, _) = feed(with_known(), [to_folder(), typed("/work/x")].concat());
    assert!(!folder_missing(&model, model.form().expect("a form")));
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/work/x".into()));
}

/// A path typed filters by its start, not by its letters, and Enter makes
/// only in the folder typed, once it is known to be there, or in one picked.
#[test]
fn a_path_typed_is_the_folder_or_one_picked() {
    // A folder known whose letters, but not whose start, hold the path typed.
    let model = feed(
        with_known(),
        [session("/h/k3", "claude-2", "/work/apps/billing")],
    )
    .0;
    let (model, _) = feed(model, [to_folder(), typed("/work/api")].concat());
    let (model, effects) = feed(
        model,
        [answer("/work", Some(&["apps", "x"])), code(KeyCode::Enter)],
    );
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(listed(&model), Vec::<String>::new());
    assert!(folder_missing(
        &model,
        model.form().expect("the form stays")
    ));

    // A folder that starts with the path typed is listed, but not made in;
    // the field is not red, as the path may be typed on to it, and the form
    // says how to reach it.
    let (model, _) = feed(with_known(), [to_folder(), typed("/tmp/a")].concat());
    let (model, effects) = feed(
        model,
        [answer("/tmp", Some(&["abc"])), code(KeyCode::Enter)],
    );
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(listed(&model), owned(&["/tmp/abc"]));
    let form = model.form().expect("the form stays");
    assert!(!folder_missing(&model, form));
    assert_eq!(
        form.error.as_deref(),
        Some("/tmp/a is not a folder: Tab completes it, \u{2193} picks one")
    );
    // Picked with the arrows, it is.
    let (_, effects) = feed(model, [code(KeyCode::Down), code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/tmp/abc".into()));
}

/// The folder picked is kept by its path, so a folder the list gains before
/// it, from the tree or a listing, moves no pick.
#[test]
fn the_folder_picked_stays_as_the_list_changes() {
    let (model, _) = feed(with_known(), to_folder());
    let (model, _) = feed(model, [code(KeyCode::Down), code(KeyCode::Down)]);
    assert_eq!(
        model.form().expect("a form").picked.as_deref(),
        Some("/work/x")
    );
    // A project whose folder the list shows before the one picked.
    let (model, _) = feed(model, [project("/a", "aa", "/aaa")]);
    assert_eq!(listed(&model)[1], "/aaa");
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/work/x".into()));

    // A listing that puts the folder typed first, after one was picked.
    let model = feed(with_known(), [session("/h/k3", "claude-2", "/srv/x")]).0;
    let (model, _) = feed(model, [to_folder(), typed("/srv")].concat());
    assert_eq!(listed(&model), owned(&["/srv/x"]));
    let (model, _) = feed(model, [code(KeyCode::Down), answer("/", Some(&["srv"]))]);
    assert_eq!(listed(&model), owned(&["/srv", "/srv/x"]));
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/srv/x".into()));
}

/// A folder picked that the list no longer shows, as its session ended, is
/// not swapped for another: no row is lit, a key in another field keeps the
/// pick, and Enter starts nothing, says it is gone and clears the pick.
#[test]
fn a_folder_picked_that_goes_starts_nothing() {
    let (model, _) = feed(with_known(), to_folder());
    let (model, _) = feed(model, [code(KeyCode::Down), code(KeyCode::Down)]);
    let form = model.form().expect("a form");
    assert_eq!(form.picked.as_deref(), Some("/work/x"));
    let gone = Input::Watched(Event::Ended(p("/h/k2")));
    let (model, _) = feed(model, [gone, code(KeyCode::Tab), key('x')]);
    assert!(!listed(&model).contains(&"/work/x".to_string()));
    let form = model.form().expect("a form");
    assert_eq!(
        (form.picked.as_deref(), picked_row(&model, form)),
        (Some("/work/x"), None)
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(
        (form.error.as_deref(), form.picked.as_deref()),
        (Some("/work/x is gone: pick another"), None)
    );
}

/// Enter on a path typed whose folder's listing has not answered says so in
/// the form, and makes nothing; the answer takes the word away.
#[test]
fn enter_before_the_listing_says_it_is_looking() {
    let (model, _) = feed(with_known(), [to_folder(), typed("/srv/data")].concat());
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("the form stays");
    assert_eq!(form.error.as_deref(), Some("looking\u{2026}"));
    assert!(!folder_missing(&model, form));
    let (model, _) = feed(model, [answer("/srv", Some(&["data"]))]);
    assert_eq!(model.form().expect("a form").error, None);
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/srv/data".into()));
}

/// An empty folder field completes nothing: Tab moves to the next field.
#[test]
fn tab_on_an_empty_folder_field_moves_on() {
    let inputs = [
        to_folder(),
        vec![code(KeyCode::Backspace), code(KeyCode::Tab)],
    ]
    .concat();
    let (model, _) = feed(with_known(), inputs);
    let form = model.form().expect("a form");
    assert_eq!((form.at, form.folder.as_str()), (FormField::Name, ""));
    // Nor do letters, which filter and are no path.
    let inputs = [to_folder(), typed("wo"), vec![code(KeyCode::Tab)]].concat();
    let (model, _) = feed(with_known(), inputs);
    let form = model.form().expect("a form");
    assert_eq!((form.at, form.folder.as_str()), (FormField::Name, "wo"));
}

/// A listing the edges cut at 200 is asked again, of the names that start
/// with the part typed, so a folder past the cut is there.
#[test]
fn a_listing_cut_is_asked_again_by_the_part_typed() {
    let (model, effects) = feed(with_known(), [to_folder(), typed("/big/")].concat());
    assert_eq!(lists(&effects).last(), Some(&asked("/big", "")));
    let first: Vec<String> = (0..200).map(|n| format!("a{n:03}")).collect();
    let first: Vec<&str> = first.iter().map(String::as_str).collect();
    let (model, effects) = feed(model, [answer("/big", Some(&first))]);
    assert_eq!(lists(&effects), vec![]);
    let (model, effects) = feed(model, typed("z"));
    assert_eq!(lists(&effects), vec![asked("/big", "z")]);
    let (model, effects) = feed(model, [answer_from("/big", "z", Some(&["zeta"])), key('e')]);
    assert_eq!(listed(&model), owned(&["/big/zeta"]));
    // Not cut, it holds every name that starts with more typed.
    assert_eq!(lists(&effects), vec![]);
    let (_, effects) = feed(model, [typed("ta"), vec![code(KeyCode::Enter)]].concat());
    assert_eq!(lists(&effects), vec![]);
    assert_eq!(started_in(&effects), Some("/big/zeta".into()));
}

#[test]
fn a_late_listing_is_ignored() {
    let mut inputs = to_folder();
    inputs.extend(typed("/work/"));
    inputs.extend((0..6).map(|_| code(KeyCode::Backspace)));
    inputs.extend(typed("/repo/"));
    let (model, _) = feed(with_known(), inputs);
    let before = listed(&model);
    let (model, _) = feed(model, [answer("/work", Some(&["a", "b"]))]);
    assert_eq!(listed(&model), before);
    assert!(!listed(&model).contains(&"/work/a".to_string()));
    // One of hidden folders, asked for none, is late too.
    let (model, _) = feed(model, [answer_from("/repo", ".", Some(&[".git"]))]);
    assert_eq!(listed(&model), before);
    let (model, _) = feed(model, [answer("/repo", Some(&["src"]))]);
    assert!(listed(&model).contains(&"/repo/src".to_string()));
    // Late after the answer of the folder typed now, it leaves that answer
    // as it is and asks for nothing.
    let (model, effects) = feed(model, [answer("/work", Some(&["a"]))]);
    assert!(listed(&model).contains(&"/repo/src".to_string()));
    assert_eq!(lists(&effects), vec![]);
    // With no form open, a listing changes nothing and draws nothing new.
    let (model, _) = feed(model, [code(KeyCode::Esc)]);
    let (model, _) = feed(model, [answer("/repo", Some(&["src"]))]);
    assert_eq!(model.mode(), &Mode::Work);
}

/// A frontend opened at `/work`, showing `/`, with project `/g`, labelled
/// `dev`, in folder `/repo`.
fn at_root() -> Model {
    let begun = start("main", false, TERM, folder("/work"))
        .expect("a view starts")
        .0;
    let inputs = [
        viewed(&["/", "/g"]),
        project("/g", "dev", "/repo"),
        Input::Watched(Event::Live),
    ];
    feed(begun, inputs).0
}

/// The make among `effects`, as a label and a folder.
fn the_make(effects: &[Effect]) -> Option<(String, String)> {
    calls(effects).into_iter().find_map(|op| match op {
        Op::Make { label, folder: at } => Some((
            label.as_str().to_string(),
            at.as_path().display().to_string(),
        )),
        _ => None,
    })
}

#[test]
fn a_project_is_made_from_a_folder_picked() {
    let (model, effects) = feed(at_root(), [prefix(), key('w')]);
    assert_eq!(calls(&effects), vec![]);
    let form = model.form().expect("a form");
    assert_eq!(form.kind, FormKind::Project);
    assert_eq!((form.at, form.picked.as_deref()), (FormField::Folder, None));
    assert_eq!((form.name.as_str(), form.named), ("work", false));
    assert_eq!(
        choices(&model),
        vec![
            ("/work".to_string(), Some("(here)")),
            ("/repo".to_string(), None)
        ]
    );
    let (model, _) = feed(model, [code(KeyCode::Down)]);
    let form = model.form().expect("a form");
    assert_eq!(
        (form.picked.as_deref(), form.name.as_str()),
        (Some("/repo"), "repo")
    );
    let (model, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(the_make(&effects), Some(("repo".into(), "/repo".into())));
    assert_eq!(model.mode(), &Mode::Work);

    // Tab goes round its two fields: the folder, then the name.
    let (model, _) = feed(at_root(), [prefix(), key('w'), code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").at, FormField::Name);
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").at, FormField::Folder);

    // A folder typed and listed names it too.
    let mut inputs = vec![prefix(), key('w')];
    inputs.extend(typed("/srv/shop-api"));
    inputs.push(answer("/srv", Some(&["shop-api"])));
    let (model, _) = feed(at_root(), inputs);
    assert_eq!(model.form().expect("a form").name, "shop-api");
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(
        the_make(&effects),
        Some(("shop-api".into(), "/srv/shop-api".into()))
    );
}

#[test]
fn a_typed_project_name_stays() {
    let mut inputs = vec![prefix(), key('w'), code(KeyCode::Tab)];
    inputs.extend((0.."work".len()).map(|_| code(KeyCode::Backspace)));
    inputs.extend(typed("api"));
    inputs.extend([back_tab(), code(KeyCode::Down)]);
    let (model, _) = feed(at_root(), inputs);
    let form = model.form().expect("a form");
    assert_eq!(
        (form.at, form.picked.as_deref()),
        (FormField::Folder, Some("/repo"))
    );
    assert_eq!((form.name.as_str(), form.named), ("api", true));
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(the_make(&effects), Some(("api".into(), "/repo".into())));
}

/// What workspaces answers a make that drew `/q7`, of `label` in `at`.
fn made(label: &str, at: &str) -> Input {
    let make = Op::Make {
        label: Label::parse(label).expect("a label"),
        folder: folder(at),
    };
    let value = serde_json::json!({"path": "/q7", "label": label, "folder": at});
    Input::Answer(make, mux_frontend_tui::Reply::Value(value))
}

#[test]
fn after_a_project_is_made_a_session_is_offered() {
    let (model, effects) = feed(at_root(), [prefix(), key('w'), code(KeyCode::Enter)]);
    assert_eq!(the_make(&effects), Some(("work".into(), "/work".into())));
    let (model, _) = feed(model, [made("work", "/work")]);
    assert_eq!(model.mode(), &Mode::Work, "offered once the tree shows it");
    let (model, _) = feed(model, [project("/q7", "work", "/work")]);
    let form = model.form().expect("a session offered");
    assert_eq!(form.kind, FormKind::Session(p("/q7")));
    assert_eq!(
        (form.folder.as_str(), form.name.as_str()),
        ("/work", "claude-1")
    );
    assert_eq!(
        model.toast(),
        Some("made work \u{b7} /work"),
        "the toast stays"
    );

    // Esc skips it.
    let (skipped, effects) = feed(model, [code(KeyCode::Esc)]);
    assert_eq!((calls(&effects), skipped.mode()), (vec![], &Mode::Work));

    // Enter starts it in the new project.
    let inputs = [
        prefix(),
        key('w'),
        code(KeyCode::Enter),
        made("work", "/work"),
        project("/q7", "work", "/work"),
        code(KeyCode::Enter),
    ];
    let (_, effects) = feed(at_root(), inputs);
    let Some(Op::Start {
        parent, folder: at, ..
    }) = the_start(&effects)
    else {
        panic!("a start: {effects:?}")
    };
    assert_eq!((parent, at), (p("/q7"), Some(folder("/work"))));

    // Not over a mode the user went on to, and not for a project another
    // made.
    let inputs = [
        prefix(),
        key('w'),
        code(KeyCode::Enter),
        made("work", "/work"),
        prefix(),
        project("/q7", "work", "/work"),
    ];
    let (model, _) = feed(at_root(), inputs);
    assert_eq!(model.mode(), &Mode::Prefix);
    let (model, _) = feed(at_root(), [project("/q8", "other", "/srv")]);
    assert_eq!(model.mode(), &Mode::Work);
}

/// A project made offers its session form only while it is what is
/// pending: a start answered before the tree shows the project takes its
/// place, and the offer with it.
#[test]
fn an_offer_goes_when_another_is_pending() {
    let start = Op::Start {
        parent: p("/g"),
        label: Label::parse("x").expect("a label"),
        command: bridge("claude"),
        kind: Kind::Session,
        folder: Some(folder("/repo")),
        size: None,
    };
    let value = serde_json::to_value(Process {
        path: p("/g/k9"),
        label: Label::parse("x").expect("a label"),
        command: bridge("claude"),
        status: Status::Running,
        kind: Kind::Session,
        folder: folder("/repo"),
    })
    .expect("a value");
    let inputs = [
        prefix(),
        key('w'),
        code(KeyCode::Enter),
        made("work", "/work"),
        Input::Answer(start, mux_frontend_tui::Reply::Value(value)),
        project("/q7", "work", "/work"),
    ];
    let (model, _) = feed(at_root(), inputs);
    assert_eq!(model.mode(), &Mode::Work);
}

/// An agent's letter picks it in either case.
#[test]
fn an_agents_letter_ignores_case() {
    let upper = |c: char| Input::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT));
    let (model, _) = feed(in_project(&[]), [prefix(), key('a'), upper('O')]);
    assert_eq!(offered(&model), "opencode");
    let (model, _) = feed(model, [upper('C')]);
    assert_eq!(offered(&model), "claude");
}

/// A press of the left button at (`column`, `row`).
fn click(column: u16, row: u16) -> Input {
    Input::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    })
}

fn drawn(model: &Model, size: TermSize) -> (Buffer, Option<Position>) {
    let mut terminal = Terminal::new(TestBackend::new(size.cols, size.rows)).expect("a terminal");
    terminal.hide_cursor().expect("hidden");
    terminal.draw(|frame| draw(model, frame)).expect("a draw");
    let at = terminal.get_cursor_position().expect("a cursor");
    let shown = terminal.backend().cursor_visible().then_some(at);
    (terminal.backend().buffer().clone(), shown)
}

/// The row of the form that shows `row`.
fn row_of(model: &Model, row: &FormRow) -> u16 {
    form_rows(model)
        .into_iter()
        .find(|(_, r)| r == row)
        .map(|(y, _)| y)
        .expect("a row")
}

#[test]
fn the_form_fits_a_small_terminal() {
    let small = TermSize { rows: 9, cols: 36 };
    for (rows, cols) in (1..=14u16).flat_map(|r| (1..=70u16).map(move |c| (r, c))) {
        let size = TermSize { rows, cols };
        let mut model = with_known();
        model = feed(model, [Input::Resized(size)]).0;
        let (model, _) = feed(model, to_folder());
        let rect = form_rect(&model);
        let screen = Rect::new(0, 0, cols, rows);
        assert_eq!(rect.intersection(screen), rect, "{size:?}: {rect:?}");
        // Inside its border, at most 8 list rows, as many as fit.
        let rows_in = form_rows(&model);
        let listed = rows_in
            .iter()
            .filter(|(_, r)| matches!(r, FormRow::Choice(_)))
            .count();
        assert!(listed <= 8);
        for (y, _) in &rows_in {
            assert!(
                *y > rect.y && *y + 1 < rect.y + rect.height,
                "{size:?}: {y} in {rect:?}"
            );
        }
        // Drawn only inside the box: the rest is as with the form gone,
        // but the foot, which names the form's keys.
        let (with, _) = drawn(&model, size);
        let (gone, _) = drawn(&feed(model, [code(KeyCode::Esc)]).0, size);
        for (x, y) in (0..rows.saturating_sub(1)).flat_map(|y| (0..cols).map(move |x| (x, y))) {
            if !rect.contains(Position::new(x, y)) {
                assert_eq!(with[(x, y)], gone[(x, y)], "{size:?} at {x},{y}");
            }
        }
        if size == small {
            assert_eq!(rect.width, 32, "the screen less 4");
            assert!((1..4).contains(&listed), "fewer rows: {listed}");
        }
    }
    // On a terminal with room, 60 wide, centred, every row its own.
    let (model, _) = feed(with_known(), to_folder());
    let rect = form_rect(&model);
    assert_eq!((rect.x, rect.width), (10, 60));
    assert_eq!(rect.height, 2 + 3 + 4, "three fields and four folders");
}

/// Review focus 4: on any terminal down to 1 by 1, the card, the key
/// guide, both palettes, the keys sheet and each menu, a tab's, a pane's
/// and a project row's, each lie on the screen and draw nothing past
/// their box but the foot; under 30 by 7 the card is one line.
#[test]
fn every_overlay_fits_a_small_terminal() {
    use mux_frontend_tui::logic::chrome::{
        Spot, card_rect, guide_rect, help_rect, menu_rect, palette_rect, spot,
    };
    let right = |at: (u16, u16)| {
        Input::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: at.0,
            row: at.1,
            modifiers: KeyModifiers::NONE,
        })
    };
    // The first cell, row by row, where `model` has `wanted`.
    let find = |model: &Model, size: TermSize, wanted: &Spot| {
        (0..size.rows)
            .flat_map(|y| (0..size.cols).map(move |x| (x, y)))
            .find(|(x, y)| spot(model, *x, *y) == *wanted)
    };
    let mut menus = [0; 3];
    for (rows, cols) in (1..=14u16).flat_map(|r| (1..=70u16).map(move |c| (r, c))) {
        let size = TermSize { rows, cols };
        let screen = Rect::new(0, 0, cols, rows);
        let empty = feed(in_project(&[]), [Input::Resized(size)]).0;
        let rect = card_rect(&empty);
        assert_eq!(rect.intersection(screen), rect, "card {size:?}: {rect:?}");
        let area = empty.area();
        if area.cols.get() < 30 || area.rows.get() < 7 {
            assert!(rect.is_empty(), "{size:?}: {rect:?}");
        }
        let _ = drawn(&empty, size);
        let made = || {
            feed(
                in_project(&[("/g/fa", "feature-a")]),
                [Input::Resized(size)],
            )
            .0
        };
        let busy = made();
        let tab = find(&busy, size, &Spot::Tab(p("/g")));
        let pane = find(&busy, size, &Spot::Pane(p("/g/fa")));
        let row = find(&busy, size, &Spot::Row(p("/g")));
        let mut opened: Vec<(&str, Vec<Input>)> = vec![
            ("guide", vec![prefix()]),
            ("go to", vec![prefix(), key(' ')]),
            ("commands", vec![prefix(), key(':')]),
            ("keys", vec![prefix(), key('?')]),
        ];
        for (at, what, count) in [
            (tab, "tab menu", 0),
            (pane, "pane menu", 1),
            (row, "row menu", 2),
        ] {
            if let Some(at) = at {
                opened.push((what, vec![right(at)]));
                menus[count] += 1;
            }
        }
        for (what, inputs) in opened {
            let (model, _) = feed(made(), inputs);
            let boxes = [
                guide_rect(&model),
                palette_rect(&model),
                help_rect(&model),
                menu_rect(&model),
            ];
            for rect in boxes {
                assert_eq!(rect.intersection(screen), rect, "{what} {size:?}: {rect:?}");
            }
            // Nothing drawn past the box but the foot: the rest is as with
            // the box closed.
            let (with, _) = drawn(&model, size);
            let (closed, _) = drawn(&feed(model, [code(KeyCode::Esc)]).0, size);
            for (x, y) in (0..rows.saturating_sub(1)).flat_map(|y| (0..cols).map(move |x| (x, y))) {
                let at = Position::new(x, y);
                if !boxes.iter().any(|rect| rect.contains(at)) {
                    assert_eq!(with[(x, y)], closed[(x, y)], "{what} {size:?} at {x},{y}");
                }
            }
        }
    }
    assert!(
        menus.iter().all(|n| *n > 0),
        "every menu opened somewhere: {menus:?}"
    );
}

/// With more folders than 8, the list shows 8 rows, and scrolls to keep the
/// one picked in them.
#[test]
fn the_list_shows_at_most_eight_rows() {
    let mut inputs: Vec<Input> = (0..10)
        .map(|n| session(&format!("/g/s{n}"), &format!("s{n}"), &format!("/f{n}")))
        .collect();
    inputs.extend(to_folder());
    let (model, _) = feed(with_known(), inputs);
    assert!(listed(&model).len() > 8, "{:?}", listed(&model));
    let rows = |model: &Model| -> Vec<usize> {
        (form_rows(model).into_iter())
            .filter_map(|(_, r)| match r {
                FormRow::Choice(at) => Some(at),
                _ => None,
            })
            .collect()
    };
    assert_eq!(rows(&model), (0..8).collect::<Vec<_>>());
    let last = listed(&model).len() - 1;
    let (model, _) = feed(model, [code(KeyCode::Up)]);
    assert_eq!(
        model.form().expect("a form").picked.as_ref(),
        listed(&model).last()
    );
    assert_eq!(rows(&model), (last - 7..=last).collect::<Vec<_>>());
}

/// The box lies below the tab line and above the foot, on any terminal of
/// 5 rows or more.
#[test]
fn the_box_lies_between_the_tab_line_and_the_foot() {
    for (rows, cols) in (5..=30u16).flat_map(|r| (24..=100u16).map(move |c| (r, c))) {
        let size = TermSize { rows, cols };
        let model = feed(with_known(), [Input::Resized(size)]).0;
        let (model, _) = feed(model, to_folder());
        let rect = form_rect(&model);
        assert!(rect.y >= 1, "{size:?}: {rect:?} over the tab line");
        assert!(rect.bottom() < rows, "{size:?}: {rect:?} over the foot");
    }
}

/// A path typed from `~` filters to the folders under the home it names.
#[test]
fn a_path_from_the_home_filters_to_it() {
    let model = with_known().with_user_home(Some("/home/u".into()));
    let (model, _) = feed(model, [to_folder(), typed("~/he")].concat());
    assert_eq!(listed(&model), owned(&["/home/u/here"]));
    let (_, effects) = feed(model, [code(KeyCode::Down), code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/home/u/here".into()));
}

/// A path typed in another case than the disk's, as a disk that ignores
/// case takes it: a folder that starts with it, case ignored, is listed,
/// neither lit nor red, and Tab writes the disk's case; a folder whose
/// listing the edges answered with its real path is made in by that path.
#[test]
fn a_path_typed_in_another_case_takes_the_disks() {
    let model = with_known().with_user_home(Some("/home/u".into()));
    let (model, effects) = feed(model, [to_folder(), typed("~/repos")].concat());
    // `~/` asked for every name; `repos` typed on is among them.
    assert_eq!(lists(&effects).last(), Some(&asked("/home/u", "")));
    let (model, _) = feed(model, [answer("/home/u", Some(&["Repos", "here"]))]);
    assert_eq!(listed(&model), owned(&["/home/u/Repos"]));
    let form = model.form().expect("a form");
    assert_eq!(picked_row(&model, form), None);
    assert!(!folder_missing(&model, form));
    let (with_tab, _) = feed(model, [code(KeyCode::Tab)]);
    assert_eq!(with_tab.form().expect("a form").folder, "~/Repos/");

    let user = with_known().with_user_home(Some("/home/u".into()));
    let (model, effects) = feed(user, [to_folder(), typed("~/repos/godel/")].concat());
    assert_eq!(
        lists(&effects).last(),
        Some(&asked("/home/u/repos/godel", ""))
    );
    let real = Input::Listed {
        dir: PathBuf::from("/home/u/repos/godel"),
        start: String::new(),
        real: PathBuf::from("/home/u/Repos/godel"),
        entries: Some(vec!["src".to_string()]),
    };
    let (model, _) = feed(model, [real]);
    assert_eq!(
        listed(&model),
        owned(&["/home/u/Repos/godel", "/home/u/Repos/godel/src"])
    );
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/home/u/Repos/godel".into()));
}

/// With no agent found, every agent drawn is dim and says `not found`, the
/// one the form holds too.
#[test]
fn with_no_agent_found_every_agent_is_dim() {
    let model = in_project(&[]).with_agents_found(BTreeSet::new());
    let (model, _) = feed(model, [prefix(), key('a')]);
    let (buffer, _) = drawn(&model, TERM);
    let y = row_of(&model, &FormRow::Agents);
    let inside = form_rect(&model).right() - 1;
    let shown: Vec<_> = (agent_spans(&model).into_iter())
        .filter(|(_, x, _)| *x < inside)
        .collect();
    assert!(shown.len() >= 2, "{shown:?}");
    for (agent, x, _) in shown {
        let cell = &buffer[(x, y)];
        assert!(cell.modifier.contains(Modifier::DIM), "{}", agent.name());
        assert!(
            !cell.modifier.contains(Modifier::REVERSED),
            "{}",
            agent.name()
        );
    }
}

#[test]
fn a_click_picks_an_agent_or_a_folder_and_outside_cancels() {
    let (model, _) = feed(with_known(), [prefix(), key('a')]);
    let spans = agent_spans(&model);
    assert_eq!(spans.len(), 5);
    let (codex, x, _) = spans[3];
    assert_eq!(codex.name(), "codex");
    let y = row_of(&model, &FormRow::Agents);
    let (model, effects) = feed(model, [click(x + 1, y)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(offered(&model), "codex");
    assert_eq!(model.form().expect("a form").name, "codex-1");
    // An agent not found is not picked.
    let model = model.with_agents_found(agents(&["codex", "claude"]));
    let (pi, x, _) = agent_spans(&model)[1];
    assert_eq!(pi.name(), "pi");
    let (model, _) = feed(model, [click(x, y)]);
    assert_eq!(offered(&model), "codex");
    // A field's row moves to it, and the list shows under the folder's.
    let y = row_of(&model, &FormRow::Field(FormField::Folder));
    let (model, _) = feed(model, [click(30, y)]);
    assert_eq!(model.form().expect("a form").at, FormField::Folder);
    let y = row_of(&model, &FormRow::Choice(2));
    let (model, _) = feed(model, [click(30, y)]);
    let form = model.form().expect("a form");
    assert_eq!(
        (form.at, form.picked.as_deref()),
        (FormField::Folder, Some("/work/x"))
    );
    let y = row_of(&model, &FormRow::Field(FormField::Name));
    let (model, _) = feed(model, [click(30, y)]);
    assert_eq!(model.form().expect("a form").at, FormField::Name);
    let (_, effects) = feed(model, [code(KeyCode::Enter)]);
    assert_eq!(started_in(&effects), Some("/work/x".into()));
    // Outside the box, on a tab or a pane, cancels.
    let (model, _) = feed(with_known(), [prefix(), key('a')]);
    let rect = form_rect(&model);
    let (model, effects) = feed(model, [click(rect.x - 1, rect.y + 1)]);
    assert_eq!(calls(&effects), vec![]);
    assert_eq!(model.mode(), &Mode::Work);
}

#[test]
fn the_cursor_sits_in_the_field_at_hand() {
    let (model, _) = feed(with_known(), [prefix(), key('a')]);
    let (_, cursor) = drawn(&model, TERM);
    assert_eq!(cursor, None, "none at the agent, which is picked");
    // At the start of the placeholder while nothing is typed.
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    let (_, cursor) = drawn(&model, TERM);
    let y = row_of(&model, &FormRow::Field(FormField::Folder));
    let x = mux_frontend_tui::logic::chrome::form_text_x(&model);
    assert_eq!(cursor, Some(Position::new(x, y)));
    let (model, _) = feed(model, [key('/'), key('w')]);
    let (buffer, cursor) = drawn(&model, TERM);
    let y = row_of(&model, &FormRow::Field(FormField::Folder));
    let at = cursor.expect("a cursor");
    assert_eq!(at.y, y);
    let before: String = (at.x - 2..at.x)
        .map(|x| buffer[(x, y)].symbol().to_string())
        .collect();
    assert_eq!(before, "/w");
    // Tab completes `/w` to `/work`, the part both folders known share; the
    // next goes to the name.
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    assert_eq!(model.form().expect("a form").folder, "/work");
    let (model, _) = feed(model, [code(KeyCode::Tab)]);
    let (buffer, cursor) = drawn(&model, TERM);
    let y = row_of(&model, &FormRow::Field(FormField::Name));
    let at = cursor.expect("a cursor");
    assert_eq!(at.y, y);
    let name = model.form().expect("a form").name.clone();
    let width = u16::try_from(name.len()).expect("short");
    let before: String = (at.x - width..at.x)
        .map(|x| buffer[(x, y)].symbol().to_string())
        .collect();
    assert_eq!(before, name);
}
